//! 改动列表各行行尾的按钮：同一套顺序、目录的回滚，以及其他仓库的行就地操作、不切换仓库。

use super::*;

/// 返回 `git -C repo args` 的标准输出（去掉末尾的换行）。
fn git_output(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// 放弃已勾选的更改：整个勾上的文件回滚，只勾上一处改动的文件只放弃这一处，没有勾上的文件不动。
#[test]
fn discarding_the_checked_changes_keeps_the_unchecked_ones() {
    let dir = search_folder("git-discard-checked");
    if !long_repo(&dir) {
        return;
    }
    winc_backend::fs::write(dir.join("src/config.rs"), "\n").unwrap();
    let Some((mut app, root)) = open_git_app(&dir, false) else {
        return;
    };
    let file = root.join("src/main.rs");
    app.git_preview_changes(&file);
    paint(&mut app);
    // 勾掉第二处改动（删掉 `value_50`），只放弃第一处（`value_5` 的修改）。
    app.press_diff(DiffTarget::Include(1));

    choose_in_branch_menu(&mut app, MenuCommand::CommitDiscardChecked);
    git_wait(&mut app, |app| !app.git.commit.busy);

    assert_eq!(
        git_output(&root, &["status", "--porcelain"]),
        " M src/main.rs\n?? src/new.rs"
    );
    let disk = std::fs::read_to_string(&file).unwrap();
    assert!(disk.contains("let value_5 = 5;\n") && !disk.contains("value_50"));
    // 留下的只有勾掉的那处改动：文件不再勾上。
    let status = app.git.status.clone().unwrap();
    let entry = status.entries.iter().find(|e| e.path == file).unwrap();
    assert_eq!(app.git.commit.file_state(entry), None);
    let _ = std::fs::remove_dir_all(&root);
}
