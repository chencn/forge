//! 格式化与修复的测试：⇧⌥F、右键菜单、保存时格式化、项目自带的工具。
//!
//! 测试使用冒充格式化工具的小脚本，不依赖机器上安装了哪些工具。

use super::*;
use winc_editor::format::Task;

/// 创建测试项目目录：包含 `src/main.rs`、`app.js`，以及存放冒充工具的 `bin` 目录。
///
/// `bin` 目录不在 `PATH` 中。
fn format_folder(name: &str) -> PathBuf {
    let dir = sample_folder(name);
    std::fs::write(
        dir.join("src/main.rs"),
        "fn main() {\n  run();\n  stop();\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.js"), "let a = 1\n").unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    dir
}

/// 在 `dir` 中写入冒充格式化工具的 `#!/bin/sh` 脚本，设为可执行并返回脚本路径。
///
/// `body` 为脚本主体。
fn fake_tool(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    winc_backend::testing::write_script(&path, &format!("#!/bin/sh\n{body}\n"));
    path
}

/// 预先运行一次 `tool`。
///
/// 新生成的程序第一次运行时 macOS 需要检查；测试并行执行或机器繁忙时，这一检查可能耗时数秒，
/// 超过保存时格式化的超时（`SAVE_TIMEOUT`，3 秒）。真正的格式化工具不是刚生成的，不受此影响。
fn warm_up(tool: &Path) {
    let _ = std::process::Command::new(tool)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// 将一个把两格缩进改为四格的冒充格式化工具设为 Rust 的格式化命令。
///
/// 该工具是幂等的：对已格式化的内容再次运行，结果不变。
fn use_reindent(app: &mut App, dir: &Path) {
    let tool = fake_tool(&dir.join("bin"), "reindent", r"sed 's/^  \([^ ]\)/    \1/'");
    warm_up(&tool);
    app.config
        .format_commands
        .insert("rust".to_owned(), format!("'{}'", tool.display()));
}

#[test]
fn edits_made_while_formatting_win() {
    let dir = format_folder("format-stale");
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/main.rs"));
    let tool = fake_tool(&dir.join("bin"), "slow", "sleep 0.3; sed 's/^  /    /'");
    app.config
        .format_commands
        .insert("rust".to_owned(), format!("'{}'", tool.display()));

    app.format_active();
    // 重复触发不会再启动第二个任务。
    app.format_active();
    assert_eq!(app.formatting_count(), 1);
    app.select(0, 0);
    app.run(Command::Insert("x".into()));
    let typed = text(&app);
    app.wait_formatting();
    assert_eq!(text(&app), typed);
    assert_eq!(
        app.status.message.as_deref(),
        Some("文件在格式化期间被修改，未应用结果")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsaved_text_is_not_replaced_by_a_command_that_reads_the_disk() {
    let dir = format_folder("format-disk");
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/main.rs"));
    let on_disk = || std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
    let saved = on_disk();
    app.config.format_commands.insert(
        "rust".to_owned(),
        r"sed 's/^  \([^ ]\)/    \1/' {file}".to_owned(),
    );
    app.select(0, 0);
    app.run(Command::Insert("// x\n".into()));
    let formatted = "// x\nfn main() {\n    run();\n    stop();\n}\n";

    // 工具读到的是未保存的内容，原文件不变。
    app.format_active();
    app.wait_formatting();
    assert_eq!(text(&app), formatted);
    assert_eq!(on_disk(), saved);

    // 保存时格式化同样处理未保存的内容。
    app.config.format_on_save = Some(true);
    app.select(0, 0);
    app.run(Command::Insert("// y\n  // z\n".into()));
    app.save_active();
    app.wait_formatting();
    assert_eq!(on_disk(), format!("// y\n    // z\n{formatted}"));
    assert_eq!(std::fs::read_dir(dir.join("src")).unwrap().count(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commands_reading_the_file_may_rewrite_it_or_only_report() {
    let dir = format_folder("format-rewrite");
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/main.rs"));
    let on_disk = || std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
    let saved = on_disk();
    // 只改写两格缩进的行，改好之后只打印处理情况。
    let body = r#"[ -n "$1" ] || exit 0
sed 's/^  \([^ ]\)/    \1/' "$1" > "$1.new"
if cmp -s "$1" "$1.new"; then rm "$1.new"; else mv "$1.new" "$1"; fi
echo 'Formatted 1 file in 0.01 seconds.'"#;
    let tool = fake_tool(&dir.join("bin"), "rewrite", body);
    warm_up(&tool);
    let command = format!("'{}' {{file}}", tool.display());
    app.config
        .format_commands
        .insert("rust".to_owned(), command);
    let formatted = "fn main() {\n    run();\n    stop();\n}\n";

    // 有无未保存修改，原文件都不被工具改写。
    for round in 0..2 {
        app.format_active();
        app.wait_formatting();
        assert_eq!(text(&app), formatted, "第 {round} 轮");
        assert_eq!(on_disk(), saved, "第 {round} 轮");
    }
    assert_eq!(app.status.message.as_deref(), Some("格式正确，无需更改"));
    assert_eq!(std::fs::read_dir(dir.join("src")).unwrap().count(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn project_tools_run_only_after_asking() {
    let dir = format_folder("format-project");
    std::fs::write(dir.join(".prettierrc"), "{}").unwrap();
    fake_tool(&dir.join("node_modules/.bin"), "prettier", "sed 's/$/;/'");
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("app.js"));

    // 尚未询问用户：不运行项目中的工具（测试中无法弹出确认框），并提示原因。
    app.format_active();
    assert_eq!(app.formatting_count(), 0);
    assert_eq!(
        app.notices.text(),
        Some("无法格式化：需要先确认是否允许运行项目中的「prettier」")
    );
    assert_eq!(text(&app), "let a = 1\n");

    // 用户选择了「运行」：记录该选择并继续格式化。
    let root = app.editor.root().unwrap().to_path_buf();
    let id = app.editor.active().unwrap().id;
    app.answer_tool_choice(ToolAnswer {
        task: Task::Format,
        id,
        save: false,
        range: None,
        folder: root.clone(),
        command: None,
        run: Some(true),
    });
    app.wait_formatting();
    assert_eq!(text(&app), "let a = 1;\n");
    assert_eq!(app.state.tool_choice(&root), Some(true));

    // 用户选择「使用系统中安装的」：到 `PATH` 中查找；找不到时说明项目使用的是哪种工具。
    app.state.set_tool_choice(&root, false);
    app.notices.clear();
    app.format_active();
    app.wait_formatting();
    assert_eq!(
        app.notices.text(),
        Some("无法格式化：项目使用 Prettier（.prettierrc），但未找到「prettier」")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_formats_first_and_always_saves() {
    let dir = format_folder("format-save");
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/main.rs"));
    use_reindent(&mut app, &dir);
    let on_disk = || std::fs::read_to_string(dir.join("src/main.rs")).unwrap();

    // 未开启「保存时格式化」：直接保存。
    app.select(0, 0);
    app.run(Command::Insert("// a\n".into()));
    app.save_active();
    assert_eq!(app.formatting_count(), 0);
    assert!(on_disk().starts_with("// a\nfn main() {\n  run();"));

    // 开启后：先格式化再保存。
    app.config.format_on_save = Some(true);
    app.run(Command::Insert("// b\n".into()));
    app.save_active();
    assert_eq!(app.formatting_count(), 1);
    app.wait_formatting();
    assert!(
        on_disk().contains("\n    run();"),
        "{:?}",
        app.status.message
    );
    assert!(!app.editor.active().unwrap().is_dirty());
    assert_eq!(
        app.status.message.as_deref(),
        Some("已保存 main.rs，使用 reindent 格式化了 2 行")
    );

    // 「保存但不格式化」（#1204）：这一次不格式化，也不按 `.editorconfig` 删行尾空白，原样写出。
    let config = dir.join(".editorconfig");
    std::fs::write(
        &config,
        "root = true\n[*]\ntrim_trailing_whitespace = true\n",
    )
    .unwrap();
    app.run(Command::Insert("// raw  \n".into()));
    app.run_action(winc_keymap::Action::SaveWithoutFormatting);
    assert_eq!(app.formatting_count(), 0);
    assert!(on_disk().contains("// raw  \n"), "{}", on_disk());
    assert!(!app.editor.active().unwrap().is_dirty());
    std::fs::remove_file(&config).unwrap();
    app.run(Command::Undo);

    // 格式化失败仍然保存，只在状态栏提示，不弹出提示条。
    let broken = fake_tool(&dir.join("bin"), "broken", "echo 'bad input' >&2; exit 2");
    warm_up(&broken);
    app.config
        .format_commands
        .insert("rust".to_owned(), format!("'{}'", broken.display()));
    app.run(Command::Insert("// c\n".into()));
    app.save_active();
    app.wait_formatting();
    assert!(on_disk().starts_with("// a\n// b\n// c\n"));
    assert_eq!(
        app.status.message.as_deref(),
        Some("已保存 main.rs，未格式化：bad input")
    );
    assert!(app.notices.is_empty());

    // 被排除的语言，以及项目中无法判断使用哪种工具且候选工具都未安装的语言：直接保存，
    // 不给任何提示。
    app.config.format_on_save_exclude = vec!["rust".to_owned()];
    app.run(Command::Insert("// d\n".into()));
    app.save_active();
    assert_eq!(app.formatting_count(), 0);
    assert_eq!(app.status.message.as_deref(), Some("已保存 main.rs"));
    app.open_path(&dir.join("app.js"));
    app.run(Command::Insert("x".into()));
    app.save_active();
    app.wait_formatting();
    assert_eq!(app.status.message.as_deref(), Some("已保存 app.js"));
    assert!(app.notices.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_from_the_close_prompt_formats_too() {
    let dir = format_folder("format-close-save");
    std::fs::write(dir.join("src/lib.rs"), "fn a() {\n  b();\n}\n").unwrap();
    let mut app = app_with(&dir, false);
    use_reindent(&mut app, &dir);
    app.config.format_on_save = Some(true);
    let on_disk = |name: &str| std::fs::read_to_string(dir.join("src").join(name)).unwrap();

    // 两个有修改的文件一起关闭，在提示框上点「保存」：逐个格式化并保存，全部保存完成后才关闭。
    app.open_path(&dir.join("src/main.rs"));
    app.run(Command::Insert("// x\n".into()));
    app.open_path(&dir.join("src/lib.rs"));
    app.run(Command::Insert("// y\n".into()));
    let ids: Vec<_> = app.editor.documents.iter().map(|d| d.id).collect();
    app.close_tabs(ids);
    assert!(app.closing.prompt.is_some());
    app.answer_save_prompt(SaveChoice::Save);
    assert_eq!(app.formatting_count(), 1);
    // 正在为关闭而格式化时再次请求关闭，不会再次弹出确认。
    app.request_quit();
    assert!(app.closing.prompt.is_none() && !app.closing.quit_requested);

    app.wait_formatting();
    assert_eq!(app.formatting_count(), 1, "第一个存好了，接着格式化第二个");
    assert_eq!(app.editor.documents.len(), 2, "都存好以前不关");
    app.wait_formatting();
    assert!(app.editor.documents.is_empty());
    assert_eq!(
        on_disk("main.rs"),
        "// x\nfn main() {\n    run();\n    stop();\n}\n"
    );
    assert_eq!(on_disk("lib.rs"), "// y\nfn a() {\n    b();\n}\n");

    // 格式化失败仍然保存并继续关闭；退出时行为相同。
    let broken = fake_tool(&dir.join("bin"), "broken", "echo nope >&2; exit 1");
    warm_up(&broken);
    app.config
        .format_commands
        .insert("rust".to_owned(), format!("'{}'", broken.display()));
    app.open_path(&dir.join("src/main.rs"));
    app.run(Command::Insert("// z\n".into()));
    app.request_quit();
    app.answer_save_prompt(SaveChoice::Save);
    app.wait_formatting();
    assert!(app.closing.quit_requested);
    // 再次打开时光标回到上次关闭时的位置（第二行开头），新的一行写在那里。
    assert!(on_disk("main.rs").starts_with("// x\n// z\n"));

    let _ = std::fs::remove_dir_all(&dir);
}
