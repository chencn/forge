//! 项目文件的测试：打开项目、目录变化写回、另存为、从会话按项目文件恢复、无效的文件。

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuTarget};

/// 规范化后的目录 `dir`。
fn canonical(dir: PathBuf) -> PathBuf {
    winc_config::files::canonicalize(&dir).unwrap()
}

/// 项目菜单中列出的命令。
fn project_menu(app: &mut App) -> Vec<MenuCommand> {
    app.open_context_menu(MenuTarget::Project, (10.0, 10.0));
    let menu = app.overlays.context_menu.take().unwrap();
    (menu.entries.into_iter())
        .filter_map(|entry| match entry {
            MenuEntry::Item(command, _) => Some(command),
            _ => None,
        })
        .collect()
}

/// 打开项目文件：第一个目录是打开的目录，其余为附加的目录，窗口用项目文件的名字；之后增减目录
/// 写回项目文件，注释、其他内容和显示名保留。
#[test]
fn a_project_file_opens_its_folders_and_records_changes() {
    let main = canonical(sample_folder("project-main"));
    let docs = canonical(sample_folder("project-docs"));
    let extra = canonical(sample_folder("project-extra"));
    let file = main.join("team.forge-project");
    let text = "{\n    // 团队项目\n    \"folders\": [\n        { \"path\": \".\" },\n        { \"path\": \"../project-docs\", \"name\": \"文档\" }\n    ],\n    \"settings\": {}\n}\n";
    std::fs::write(&file, text).unwrap();

    let mut app = blank_app(false);
    app.open_from_outside(&file);
    assert_eq!(app.editor.root(), Some(main.as_path()));
    assert_eq!(app.extra_folders(), std::slice::from_ref(&docs));
    let workspace = app.editor.workspace.as_ref().unwrap();
    assert_eq!(workspace.project(), Some(file.as_path()));
    assert_eq!(workspace.name, "team");
    assert!(
        app.editor
            .documents
            .iter()
            .all(|doc| doc.path.as_deref() != Some(&file))
    );

    // 项目的默认名称取自项目文件，也可以起名或另存为。
    let menu = project_menu(&mut app);
    assert!(menu.contains(&MenuCommand::SaveProjectAs));
    // 窗口内打开（文件树、快速打开）时作为文本编辑。
    app.open_path(&file);
    let active = app.editor.active().and_then(|doc| doc.path.clone());
    assert_eq!(active.as_deref(), Some(file.as_path()));
    assert!(menu.contains(&MenuCommand::RenameGroup));

    app.add_folder(&extra);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.starts_with("{\n    // 团队项目\n"), "{saved}");
    assert!(
        saved.contains("{ \"path\": \"../project-docs\", \"name\": \"文档\" },"),
        "{saved}"
    );
    assert!(
        saved.contains("{ \"path\": \"../project-extra\" }\n    ],\n    \"settings\": {}"),
        "{saved}"
    );
    // 现场和最近列表按项目文件记。
    let session = app.state.session_for(&file).unwrap();
    assert_eq!(session.project.as_deref(), Some(file.as_path()));
    assert_eq!(app.state.recent.first(), Some(&file));

    // 移除到只剩打开的目录：名字仍是项目的。
    app.remove_folder(&docs);
    app.remove_folder(&extra);
    assert_eq!(app.editor.workspace.as_ref().unwrap().name, "team");
    let folders = winc_config::read_project(&file).unwrap();
    assert_eq!(folders.len(), 1);
    let _ = std::fs::remove_dir_all(&main);
    let _ = std::fs::remove_dir_all(&docs);
    let _ = std::fs::remove_dir_all(&extra);
}

/// 其他编辑器的项目文件只读：按其中的目录打开，以文件名为这一组的名字，增减目录不改写原文件；
/// 可以另存为应用的项目文件。
#[test]
fn foreign_project_files_open_read_only() {
    let main = canonical(sample_folder("project-vscode-main"));
    let docs = canonical(sample_folder("project-vscode-docs"));
    let extra = canonical(sample_folder("project-vscode-extra"));
    let file = main.join("team.code-workspace");
    let text = "{\n  // VS Code\n  \"folders\": [{ \"path\": \".\" }, { \"path\": \"../project-vscode-docs\" }],\n  \"settings\": {}\n}\n";
    std::fs::write(&file, text).unwrap();
    let mut app = blank_app(false);
    app.open_from_outside(&file);
    assert_eq!(app.editor.root(), Some(main.as_path()));
    assert_eq!(app.extra_folders(), std::slice::from_ref(&docs));
    let workspace = app.editor.workspace.as_ref().unwrap();
    assert_eq!(workspace.project(), None);
    assert_eq!(workspace.name, "team");

    app.add_folder(&extra);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let session = app.state.session_for(&main).unwrap();
    assert_eq!(session.folders, [docs.clone(), extra.clone()]);
    assert_eq!(session.project, None);
    app.save_project_as(main.join("team"));
    let saved = winc_config::read_project(&main.join("team.forge-project")).unwrap();
    assert_eq!(saved.len(), 3);
    for dir in [&main, &docs, &extra] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// 项目文件列出的目录不可用时，打开项目和增减其他目录都不把它从文件中删除。
#[test]
fn unavailable_folders_stay_in_the_project_file() {
    let main = canonical(sample_folder("project-kept-main"));
    let extra = canonical(sample_folder("project-kept-extra"));
    // Forge 自己的项目文件扩展名是 `.forge-project`，只有它会被写回。
    let file = main.join("team.forge-project");
    let gone = "{ \"path\": \"../project-kept-gone\", \"name\": \"web\" }";
    let text = format!("{{\n    \"folders\": [{{ \"path\": \".\" }}, {gone}]\n}}\n");
    std::fs::write(&file, &text).unwrap();

    let mut app = blank_app(false);
    app.open_path(&main);
    app.open_from_outside(&file);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

    app.add_folder(&extra);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(gone), "{saved}");
    assert!(saved.contains("project-kept-extra"), "{saved}");
    for dir in [&main, &extra] {
        let _ = std::fs::remove_dir_all(dir);
    }
}
