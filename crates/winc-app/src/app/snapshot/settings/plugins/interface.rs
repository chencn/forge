//! 插件菜单和栏按钮的呈现及操作。

use super::*;
use crate::app::input::context_menu::{MenuEntry, MenuTarget};

/// 项目菜单中的插件项在「关闭目录」之前单独成组，条件按项目根目录判断，命令的目标是项目根目录。
#[test]
fn plugin_project_menu_items_target_the_project_root() {
    let dir = sample_folder("plugin-project-menu");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "project",
        r#"{
            "id":"project","name":"Project","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{
                "commands":[{"id":"publish","title":"Publish","command":"tool",
                             "args":["${project:root}"],"in":"background"}],
                "menus":[{"command":"project.publish","where":["project"],
                          "when":{"projectFiles":[".git"]}}]
            }
        }"#,
    );
    let mut app = blank_app(false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("project".into(), true);
    app.state.approve_plugin(
        "project",
        "1.0.0",
        &[winc_config::plugin::Permission::Process],
    );
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    let plugin_entries = |app: &mut App| {
        app.open_context_menu(MenuTarget::Project, (10.0, 10.0));
        let entries = app.overlays.context_menu.as_ref().unwrap().entries.clone();
        let at = entries.iter().position(|entry| {
            matches!(
                entry,
                MenuEntry::Item(MenuCommand::PluginContribution(_), true)
            )
        });
        (entries, at)
    };
    // 没有打开目录时没有插件一组。
    assert_eq!(plugin_entries(&mut app).1, None);

    app.open_folder_now(&dir);
    assert_eq!(plugin_entries(&mut app).1, None);
    let marker = dir.join(".git");
    winc_backend::fs::create_dir_all(&marker).unwrap();
    app.apply_changes(winc_editor::Changes {
        paths: vec![marker],
        ..Default::default()
    });
    let (entries, at) = plugin_entries(&mut app);
    let at = at.unwrap();
    assert_eq!(entries[at - 1], MenuEntry::Separator);
    assert_eq!(entries[at + 1], MenuEntry::Separator);
    assert_eq!(
        entries[at + 2],
        MenuEntry::Item(MenuCommand::CloseFolder, true)
    );
    let MenuEntry::Item(command, _) = entries[at] else {
        unreachable!()
    };
    assert_eq!(app.menu_label(command).title, "Publish");

    app.run_menu_command(command);
    let run = &app.plugin_runtime.command_runs.background[0];
    assert_eq!(run.entry.config.args, [dir.to_string_lossy()]);
    delete_for_test(&dir).unwrap();
}

/// 侧栏插件按钮画在文件树标题行上并登记命中区域，没有打开文档时也显示。
#[test]
fn sidebar_plugin_button_is_drawn_in_the_file_tree_header() {
    use winc_config::plugin::{ButtonLocation, Permission};

    let dir = sample_folder("plugin-sidebar-button");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "side",
        r#"{
            "id":"side","name":"Side","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{
                "commands":[{"id":"go","title":"Go","command":"tool","in":"background"}],
                "buttons":[{"command":"side.go","where":"sidebar","title":"Go",
                            "icon":"winc:run"}]
            }
        }"#,
    );
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("side".into(), true);
    app.state
        .approve_plugin("side", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    app.panels.sidebar.visible = true;
    app.panels.sidebar.view = crate::layout::SidebarView::Files;
    paint(&mut app);

    let rects = app.plugin_button_rects(ButtonLocation::Sidebar);
    assert_eq!(rects.len(), 1, "侧栏按钮应登记一个命中区域");
    let (rect, index) = rects[0];
    assert_eq!(
        app.plugin_button_at(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
        Some((ButtonLocation::Sidebar, index))
    );
    assert_eq!(
        app.plugin_button_tip(ButtonLocation::Sidebar, index)
            .as_deref(),
        Some("Go")
    );
    delete_for_test(&dir).unwrap();
}
