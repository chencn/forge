//! Git 模块的测试：共用的仓库与应用搭建，各项功能的测试按功能分在 `git/` 下。

use std::collections::HashMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use winc_editor::diff_view::RIGHT;

use winit::keyboard::{Key, NamedKey};

use crate::app::git::Target;
use crate::app::git::commit::CommitGroup;
use crate::app::git::form::FormKind;
use crate::app::{CommitRow, CommitTarget, DiffTarget};
use crate::keymap::Action;

use super::*;

mod blame;
mod branch;
mod combined;
mod commit;
mod diff;
mod log;
mod merge;
mod module;
mod panel;
mod question;
mod rebase;
mod repo_list;
mod repository;
mod rewrite;
mod trust;

/// 机器上没有可用的 git 时跳过该测试并返回 `true`。
///
/// 设置了 `CI` 环境变量时不允许跳过：没装 git 的环境里，Git 的测试会全部静默通过。
fn skip_without_git(reason: &str) -> bool {
    assert!(
        std::env::var_os("CI").is_none(),
        "CI 上必须能运行 git：{reason}"
    );
    eprintln!("跳过：{reason}");
    true
}

/// 打开模块后 git 不可用（未安装 git 或缺开发者工具）时跳过，跳过规则见 [`skip_without_git`]。
pub(super) fn git_unusable(app: &App) -> bool {
    match &app.git.problem {
        Some(problem) => skip_without_git(problem),
        None => false,
    }
}

/// 在 `dir` 中创建只有一次提交的仓库，再修改 `src/main.rs` 并新增 `src/new.rs`。
///
/// 机器上没有可用的 git 时返回 `false`。
///
/// # Panics
///
/// 无法读取或复制测试文件时 panic。在持续集成环境中，无法运行 git 时也会 panic。
pub(super) fn make_repo(dir: &Path) -> bool {
    let made = make_repo_inner(dir);
    if !made {
        skip_without_git("无法用 git 建测试仓库");
    }
    made
}

fn make_repo_inner(dir: &Path) -> bool {
    use_template(dir, Template::Initial, build_repo)
}

#[derive(PartialEq, Eq, Hash)]
enum Template {
    Initial,
    Log(i64),
    Panel,
    Conflict,
    ThreeWay(String, String, String),
}

#[derive(PartialEq, Eq, Hash)]
enum EntryContents {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf, bool),
}

#[derive(PartialEq, Eq, Hash)]
struct TemplateEntry {
    path: PathBuf,
    permissions: u32,
    contents: EntryContents,
}

type Templates = HashMap<(Template, Vec<TemplateEntry>), Arc<OnceLock<Option<PathBuf>>>>;
static TEMPLATES: LazyLock<Mutex<Templates>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_TEMPLATE: AtomicUsize = AtomicUsize::new(0);

fn symlink_is_directory(kind: fs::FileType) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        kind.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        false
    }
}

fn template_entry(path: &Path, in_git: bool) -> io::Result<()> {
    if in_git
        && (path.extension().is_some_and(|ext| ext == "lock")
            || path
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"tmp_obj_")))
    {
        return Err(ErrorKind::WouldBlock.into());
    }
    Ok(())
}

fn read_template_entries(
    root: &Path,
    dir: &Path,
    entries: &mut Vec<TemplateEntry>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let relative = path.strip_prefix(root).unwrap();
        template_entry(relative, relative.starts_with(".git"))?;
        let metadata = fs::symlink_metadata(&path)?;
        let kind = metadata.file_type();
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        };
        #[cfg(not(unix))]
        let permissions = u32::from(metadata.permissions().readonly());
        let contents = if kind.is_symlink() {
            EntryContents::Symlink(fs::read_link(&path)?, symlink_is_directory(kind))
        } else if kind.is_dir() {
            read_template_entries(root, &path, entries)?;
            EntryContents::Directory
        } else {
            assert!(kind.is_file(), "{}", path.display());
            EntryContents::File(fs::read(&path)?)
        };
        entries.push(TemplateEntry {
            path: relative.to_path_buf(),
            permissions,
            contents,
        });
    }
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path, in_git: bool) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        template_entry(&from, in_git)?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            let target = fs::read_link(&from)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, to)?;
            #[cfg(windows)]
            if symlink_is_directory(kind) {
                std::os::windows::fs::symlink_dir(target, to)?;
            } else {
                std::os::windows::fs::symlink_file(target, to)?;
            }
        } else if kind.is_dir() {
            fs::create_dir(&to)?;
            copy_tree(&from, &to, in_git || entry.file_name() == ".git")?;
            fs::set_permissions(to, entry.metadata()?.permissions())?;
        } else if kind.is_file() {
            fs::copy(from, to)?;
        } else {
            return Err(ErrorKind::Unsupported.into());
        }
    }
    Ok(())
}

fn clear_tree(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if symlink_is_directory(kind) {
            fs::remove_dir(path)?;
        } else if kind.is_dir() {
            clear_tree(&path)?;
            fs::remove_dir(path)?;
        } else {
            #[cfg(windows)]
            if kind.is_file() {
                let mut permissions = entry.metadata()?.permissions();
                if permissions.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    permissions.set_readonly(false);
                    fs::set_permissions(&path, permissions)?;
                }
            }
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn use_template(dir: &Path, template: Template, build: impl FnOnce(&Path) -> bool) -> bool {
    // 已建仓库的索引和引用也参与比较，以保留调用方预先建立的提交与暂存状态。
    let mut entries = Vec::new();
    match read_template_entries(dir, dir, &mut entries) {
        Ok(()) => {}
        // Git 的临时文件或锁文件可能在读目录后消失，跳过这次缓存。
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::WouldBlock) => {
            return build(dir);
        }
        Err(err) => panic!("无法读取仓库模板输入 {}：{err}", dir.display()),
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let slot = TEMPLATES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry((template, entries))
        .or_default()
        .clone();
    let mut build = Some(build);
    let mut made = false;
    let source = slot.get_or_init(|| {
        made = build.take().unwrap()(dir);
        if made { save_template(dir) } else { None }
    });
    match (build, source) {
        (None, _) => made,
        (Some(_), Some(source)) => {
            clear_tree(dir).unwrap();
            copy_tree(source, dir, false).unwrap();
            true
        }
        (Some(build), None) => build(dir),
    }
}

fn save_template(dir: &Path) -> Option<PathBuf> {
    let base = std::env::temp_dir()
        .join(format!("winc-snapshot-{}", std::process::id()))
        .join("_git_templates");
    fs::create_dir_all(&base).unwrap();
    let destination = std::iter::repeat_with(|| NEXT_TEMPLATE.fetch_add(1, Ordering::Relaxed))
        .map(|index| base.join(index.to_string()))
        .find(|path| match fs::create_dir(path) {
            Ok(()) => true,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
            Err(error) => panic!("无法创建仓库模板 {}：{error}", path.display()),
        })
        .unwrap();
    if let Err(err) = copy_tree(dir, &destination, false) {
        clear_tree(&destination).unwrap();
        fs::remove_dir(&destination).unwrap();
        assert!(
            matches!(err.kind(), ErrorKind::NotFound | ErrorKind::WouldBlock),
            "无法复制仓库模板 {}：{err}",
            dir.display()
        );
        return None;
    }
    Some(destination)
}

fn git_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        #[cfg(target_os = "macos")]
        if let Ok(output) = Command::new("/usr/bin/xcode-select").arg("-p").output()
            && output.status.success()
        {
            let dir = String::from_utf8_lossy(&output.stdout);
            let direct = Path::new(dir.trim()).join("usr/bin/git");
            if direct.is_file() {
                return direct;
            }
        }
        PathBuf::from("git")
    })
}

fn build_repo(dir: &Path) -> bool {
    let git = |args: &[&str]| {
        Command::new(git_program())
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q", "-b", "main"]) || !git(&["add", "."]) {
        return false;
    }
    // 仓库自己的配置：winc 提交时不依赖本机的全局身份和签名设置。直接写入配置文件，每个仓库
    // 少启动三次 git 进程。
    let config = dir.join(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap_or_default();
    text.push_str("[user]\n\tname = t\n\temail = t@t\n[commit]\n\tgpgsign = false\n");
    if std::fs::write(&config, text).is_err() {
        return false;
    }
    if !git(&["commit", "-q", "-m", "first"]) {
        return false;
    }
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("src/new.rs"), "\n").unwrap();
    true
}

/// 在 `dir` 中创建 60 行的仓库，改一处、删一行，用于测试差异的折叠与跳转。
fn long_repo(dir: &Path) -> bool {
    let text: String = (0..60).map(|i| format!("let value_{i} = {i};\n")).collect();
    std::fs::write(dir.join("src/main.rs"), &text).unwrap();
    if !make_repo(dir) {
        return false;
    }
    let changed = text
        .replace("let value_5 = 5;", "let value_5 = 500;")
        .replace("let value_50 = 50;\n", "");
    std::fs::write(dir.join("src/main.rs"), changed).unwrap();
    true
}

/// 弹出 `command` 所在的菜单（分支的操作菜单、储藏那一行的菜单，或提交视图的「⋯」）并选中它；
/// 测试中没有系统菜单，选中即执行。
fn choose_in_branch_menu(app: &mut App, command: crate::app::MenuCommand) {
    use crate::app::MenuCommand::{GitBranch, GitStashOp};
    use crate::app::input::context_menu::MenuTarget;
    let target = match command {
        GitBranch(_, index) => MenuTarget::BranchOps(index),
        GitStashOp(_, index) => MenuTarget::StashRow(index),
        _ => MenuTarget::CommitMore,
    };
    app.open_context_menu(target, (0.0, 0.0));
    app.run_menu_command(command);
}

/// 轮询 Git 的后台结果（状态、提交、分支操作），直到 `done` 成立；超过 10 秒时 panic。
///
/// 这些结果在后台线程上完成，机器繁忙时晚于测试的下一步。
fn git_wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut wait_ms = 1;
    while !done(app) {
        assert!(
            std::time::Instant::now() < deadline,
            "等待 Git 的后台结果超时"
        );
        app.poll_git();
        app.poll_commit();
        app.poll_branch_ops();
        if done(app) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        wait_ms = if wait_ms == 1 { 2 } else { 5 };
    }
}

/// 按窗口内提示框的第 `button` 个按钮：第一个是默认按钮，最后一个是「取消」。
///
/// 推送和发布由推送对话框确认：没有提示框而开着推送对话框时，第一个按钮是它的主按钮，其余
/// 是「取消」。
fn press_alert(app: &mut App, button: usize) {
    paint(app);
    let pushing = (app.overlays.form_dialog.as_ref())
        .is_some_and(|d| matches!(d.kind, FormKind::Transfer(_)));
    if app.overlays.alert.is_none() && pushing {
        let layout = app.dialog_layout();
        let rect = if button == 0 {
            layout.confirm
        } else {
            layout.cancel
        };
        app.click_form_dialog(rect.x + 4.0, rect.y + 4.0);
        app.poll_branch_ops();
        return;
    }
    let rect = app.overlays.alert.as_ref().unwrap().parts.buttons[button];
    app.on_mouse_move(rect.x + 4.0, rect.y + 4.0);
    app.alert_mouse_down();
}

/// 在测试仓库 `dir` 中运行 `git` 命令，失败时 panic。
pub(super) fn git_in(dir: &Path, args: &[&str]) {
    let ok = Command::new(git_program())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(ok, "git {args:?}");
}

/// 创建测试仓库、打开工作区并开启 Git 模块；git 不可用时返回 `None`（测试跳过）。
fn git_app(name: &str, long: bool) -> Option<(App, PathBuf)> {
    git_app_in(name, long, false)
}

/// 同 [`git_app`]，可选深色配色（截图用）。
fn git_app_in(name: &str, long: bool, dark: bool) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let made = if long {
        long_repo(&dir)
    } else {
        make_repo(&dir)
    };
    if !made {
        return None;
    }
    open_git_app(&dir, dark)
}

fn open_git_app(dir: &Path, dark: bool) -> Option<(App, PathBuf)> {
    let mut app = app_with(dir, dark);
    // 这些用例按原来的默认布局（勾选式、平铺）编写，显式写出来避免受 Git 模块默认值影响。
    app.config.git_staging_area = Some(false);
    app.config.git_commit_tree = Some(false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    let root = app.editor.root().unwrap().to_path_buf();
    Some((app, root))
}

/// 打开 Git 日志并改为显示全部分支，返回是否执行了打开日志的操作。
///
/// 日志默认只显示当前分支；使用本函数的测试检查包括其他分支在内的提交图。
fn show_all_log(app: &mut App) -> bool {
    let shown = app.run_action(Action::GitShowLog);
    app.change_log_query(|q| q.branches.clear());
    shown
}

/// 先建立带分支、标签及远程引用的仓库，再打开 Git 模块。
fn history_app(name: &str, days: i64, dark: bool) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let made = use_template(&dir, Template::Log(days), |dir| {
        if !build_repo(dir) {
            return false;
        }
        build_log_history(dir, days);
        true
    });
    if !made {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    open_git_app(&dir, dark)
}

/// 提交时间从 `days` 天前起每次往后一天，作者轮换。
fn build_log_history(root: &Path, days: i64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let base = now - days * 86_400;
    let mut at = base;
    let mut step = 0;
    let mut commit = |file: &str, text: &str, message: &str| {
        std::fs::write(root.join(file), text).unwrap();
        let (name, email) = [
            ("张伟", "zhang@example.com"),
            ("Alice Chen", "alice@example.com"),
        ][step % 2];
        step += 1;
        at += 86_400;
        let date = format!("{at} +0800");
        let ok = Command::new(git_program())
            .arg("-C")
            .arg(root)
            .args(["add", "."])
            .output()
            .is_ok_and(|o| o.status.success())
            && Command::new(git_program())
                .arg("-C")
                .arg(root)
                .args(["-c", &format!("user.name={name}"), "-c"])
                .arg(format!("user.email={email}"))
                .args(["commit", "-q", "-m", message])
                .env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", &date)
                .output()
                .is_ok_and(|o| o.status.success());
        assert!(ok, "commit {message}");
    };
    commit(
        "src/config.rs",
        "pub struct Config;\n",
        "配置：读取用户目录下的配置文件",
    );
    commit("src/main.rs", "fn main() { run(); }\n", "启动时先加载配置");
    git_in(root, &["switch", "-q", "-c", "feature/login"]);
    commit("src/login.rs", "pub fn login() {}\n", "登录：账号密码表单");
    commit(
        "src/login.rs",
        "pub fn login() { check(); }\n",
        "登录：失败三次后锁定\n\n连续输错三次密码锁定十分钟，防止暴力破解。",
    );
    git_in(root, &["switch", "-q", "main"]);
    commit("README.md", "# demo\n\n使用说明\n", "补充使用说明");
    // 合并在第五次提交的那天下午。
    let date = format!("{} +0800", base + 5 * 86_400 + 43_200);
    let merged = Command::new(git_program())
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=张伟", "-c", "user.email=zhang@example.com"])
        .args([
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "合并分支 feature/login",
            "feature/login",
        ])
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(merged);
    git_in(root, &["tag", "v1.0"]);
    git_in(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    commit(
        "src/main.rs",
        "fn main() { run(); log(); }\n",
        "启动日志写到文件里",
    );
    git_in(root, &["switch", "-q", "-c", "dev"]);
    commit(
        "src/config.rs",
        "pub struct Config { debug: bool }\n",
        "配置：加入调试开关",
    );
    git_in(root, &["switch", "-q", "main"]);
}
