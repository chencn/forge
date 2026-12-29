//! Git 询问对话框的测试：登录、取消、遮盖文字、主机密钥确认、操作结束时的关闭。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};

use crate::askpass::{Prompt, Question};

use super::*;

fn passphrase() -> Prompt {
    Prompt::Passphrase {
        key: "/home/me/.ssh/id_ed25519".into(),
    }
}

fn username() -> Prompt {
    Prompt::Username {
        server: "https://github.com".into(),
    }
}

/// 向 `app` 发送属于当前操作的请求，返回接收答复的通道。
fn ask(app: &mut App, prompt: Prompt) -> Receiver<String> {
    let (reply, answers) = channel();
    let id = app.git.branch.started;
    app.open_git_question(
        id,
        Question {
            prompt,
            reply,
            remember: None,
        },
    );
    answers
}

/// 创建一个正在运行操作的应用并发送 `prompt`。
fn asking(name: &str, prompt: Prompt) -> (App, Receiver<String>) {
    let dir = sample_folder(name);
    let mut app = app_with(&dir.join("short.rs"), false);
    paint(&mut app);
    app.git.branch.running = Some("推送".into());
    let answers = ask(&mut app, prompt);
    paint(&mut app);
    (app, answers)
}

fn typed(app: &mut App, text: &str) {
    app.focused_field().unwrap().insert(text);
}

fn enter(app: &mut App) {
    assert!(app.dialog_key(&Key::Named(NamedKey::Enter), "", false));
}

/// 已填写的密码只答复同一地址，不能发送给其他服务器。
#[test]
fn a_collected_password_is_not_sent_to_another_server() {
    let (mut app, _usernames) = asking("question-other-server", username());
    typed(&mut app, "me");
    enter(&mut app);
    typed(&mut app, "s3cret");
    enter(&mut app);
    let other = Prompt::Password {
        server: "https://other.example".into(),
        account: None,
    };
    let answers = ask(&mut app, other);
    assert!(answers.try_recv().is_err());
    assert!(app.overlays.form_dialog.is_some());
}

#[test]
fn the_end_of_the_operation_forgets_the_password_and_closes_the_dialog() {
    let (mut app, _answers) = asking("question-end", username());
    let id = app.git.branch.started;
    app.end_git_questions(id + 1);
    assert!(app.overlays.form_dialog.is_some());
    use crate::app::git::question::Asker;
    // 远端连接的询问结束时，只清除它自己填写的密码。
    app.git.branch.password = Some((Asker::Git(id), "s".into(), "p".into()));
    app.end_remote_questions();
    assert!(app.git.branch.password.is_some());
    app.end_git_questions(id);
    assert!(app.overlays.form_dialog.is_none());
    assert_eq!(app.git.branch.password, None);
    app.git.branch.password = Some((Asker::Remote, "s".into(), "p".into()));
    app.end_remote_questions();
    assert_eq!(app.git.branch.password, None);
    assert!(
        !app.git
            .branch
            .declined
            .load(std::sync::atomic::Ordering::Relaxed)
    );
}

#[test]
fn a_secret_cannot_be_copied_or_cut() {
    let (mut app, _answers) = asking("question-mask", passphrase());
    typed(&mut app, "s3cret");
    let field = app.focused_field().unwrap();
    assert!(field.is_masked());
    field.select_all();
    app.set_clipboard("before".into(), false);
    app.copy_field(true);
    assert_eq!(app.focused_field().unwrap().text(), "s3cret");
    assert_eq!(app.clipboard_text().as_deref(), Some("before"));
    paint(&mut app);
}

#[test]
fn cancelling_a_question_from_ssh_ends_the_connection_at_once() {
    let mut app = app_with(&sample_folder("question-remote").join("short.rs"), false);
    let abort = app.begin_connection_for_test();
    let (reply, answers) = channel();
    let prompt = Prompt::SshPassword {
        account: "me".into(),
        host: "devbox".into(),
    };
    app.open_question(
        crate::app::git::question::Asker::Remote,
        Question {
            prompt,
            reply,
            remember: None,
        },
    );
    assert!(app.overlays.form_dialog.is_some() && !abort.is_aborted());
    // 取消口令的询问：连接随即中止，`ssh` 没有机会再问第二次、第三次。
    assert!(app.dialog_key(&Key::Named(NamedKey::Escape), "", false));
    assert!(abort.is_aborted());
    assert!(answers.recv().is_err());
}

/// 远程连接询问登录密码时提供「记住密码」，默认不勾选；勾选后答复的密码在连接成功后保存到
/// 系统的凭据存储，连接失败时丢弃。同一次连接中再次询问（密码输错）时保持勾选。
#[test]
fn a_remote_login_password_is_remembered_only_when_chosen_and_connected() {
    use crate::app::git::question::Asker;

    let mut app = app_with(
        &sample_folder("question-remember-ssh").join("short.rs"),
        false,
    );
    let _abort = app.begin_connection_for_test();
    let target = "devbox.remember.test";
    let ask = |app: &mut App| {
        let (reply, answers) = channel();
        let prompt = Prompt::SshPassword {
            account: "me".into(),
            host: "devbox".into(),
        };
        let remember = Some(Arc::new(AtomicBool::new(false)));
        app.open_question(
            Asker::Remote,
            Question {
                prompt,
                reply,
                remember,
            },
        );
        paint(app);
        answers
    };
    let checked = |app: &App| app.overlays.form_dialog.as_ref().unwrap().checkout;

    let answers = ask(&mut app);
    assert!(app.question_remembers());
    assert!(!checked(&app));
    typed(&mut app, "wrong");
    app.overlays.form_dialog.as_mut().unwrap().checkout = true;
    enter(&mut app);
    assert_eq!(answers.try_recv().unwrap(), "wrong");
    assert!(app.remote_password_kept());

    let answers = ask(&mut app);
    assert!(checked(&app));
    typed(&mut app, "s3cret");
    enter(&mut app);
    assert_eq!(answers.try_recv().unwrap(), "s3cret");
    app.settle_remote_password(target, true);
    assert!(!app.remote_password_kept());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let saved = loop {
        let saved = crate::credentials::find_ssh(target);
        if saved.is_some() || std::time::Instant::now() > deadline {
            break saved;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let saved = saved.unwrap();
    assert_eq!(
        (saved.username.as_str(), saved.password.as_str()),
        ("me@devbox", "s3cret")
    );
    crate::credentials::forget_ssh(target);

    // 不勾选时不记下；勾选了但连接失败时同样不保存。
    let _answers = ask(&mut app);
    typed(&mut app, "s3cret");
    enter(&mut app);
    assert!(!app.remote_password_kept());
    let _answers = ask(&mut app);
    typed(&mut app, "s3cret");
    app.overlays.form_dialog.as_mut().unwrap().checkout = true;
    enter(&mut app);
    app.settle_remote_password("failed.remember.test", false);
    assert!(!app.remote_password_kept());
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(crate::credentials::find_ssh("failed.remember.test").is_none());
}
