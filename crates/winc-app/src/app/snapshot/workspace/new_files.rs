//! 命令行打开不存在的文件的测试：打开为新文件、保存时才写入磁盘，其他入口仍说明文件不存在。

use std::time::{Duration, Instant};

use winc_editor::Document;
use winc_i18n::t;

use super::*;

/// 收下后台读取的结果，直到当前标签读好。
fn wait_loaded(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.editor.active().is_some_and(Document::is_pending) {
        assert!(Instant::now() < deadline, "读取没有完成");
        std::thread::sleep(Duration::from_millis(5));
        app.poll_loads();
    }
}

fn target(path: &Path) -> crate::cli::Target {
    crate::cli::Target::path(path.to_path_buf())
}

/// 交给正在运行的窗口打开的不存在的文件：新文件，状态栏说明保存后才写入磁盘；没改过时不记入
/// 现场，关闭不询问；保存时连同不存在的目录一起建出。
#[test]
fn missing_files_handed_over_open_as_new_files() {
    let dir = sample_folder("new-file-handed");
    let path = dir.join("notes/todo.md");
    let mut app = app_with(&dir, false);
    app.open_files(&[target(&path)]);
    wait_loaded(&mut app);

    let doc = app.editor.active().unwrap();
    assert!(doc.is_new_file() && !doc.is_dirty());
    assert_eq!(app.status.message.as_deref(), Some(t!("editor-new-file")));
    assert!(app.session_tab(doc).is_none() && !path.exists());

    app.run(Command::Insert("- 买牛奶".into()));
    app.save_active();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "- 买牛奶");
    assert!(!app.editor.active().unwrap().is_new_file());

    // 没改过的新文件关闭时不询问、不写入磁盘。
    let other = dir.join("draft.txt");
    app.open_files(&[target(&other)]);
    wait_loaded(&mut app);
    let count = app.editor.tab_count();
    app.close_tab(app.editor.active.unwrap());
    assert_eq!(app.editor.tab_count(), count - 1);
    assert!(!other.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
