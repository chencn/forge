//! 交互式变基对话框的测试：从日志发起、调整顺序和处理方式、按键、开始变基。

use super::*;

/// 测试仓库 `dir` 里 `rev` 的完整提交号。
pub(super) fn rev(dir: &Path, rev: &str) -> String {
    let oid = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", rev])
        .output()
        .unwrap();
    String::from_utf8(oid.stdout).unwrap().trim().to_owned()
}

/// 打开有 `a`、`b`、`c`、`d` 四个提交的仓库，每个提交新增一个同名的 `.txt` 文件。
pub(super) fn four_commits(name: &str) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let mut ready = run(&["init", "-q", "-b", "main"])
        && run(&["config", "user.name", "t"])
        && run(&["config", "user.email", "t@t"])
        && run(&["config", "commit.gpgsign", "false"]);
    for name in ["a", "b", "c", "d"] {
        std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
        ready = ready && run(&["add", "--all"]) && run(&["commit", "-q", "-m", name]);
    }
    if !ready {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    Some((app, dir))
}

pub(super) fn subjects(dir: &Path) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["log", "--format=%s"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines().map(str::to_owned).collect()
}
