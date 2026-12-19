//! 远程连接的登录密码的测试：自动填入、拒绝后删除、目标改指其他主机，使用进程内的凭据表。

use std::sync::mpsc::{Receiver, channel};

use super::*;

/// 返回 `用户@主机` 的登录密码请求和接收答复的通道。
fn asked(account: &str, host: &str) -> (Question, Receiver<String>) {
    let (reply, answers) = channel();
    let prompt = Prompt::SshPassword {
        account: account.into(),
        host: host.into(),
    };
    let question = Question {
        prompt,
        reply,
        remember: None,
    };
    (question, answers)
}

/// 保存过的密码自动填入一次；`ssh` 再次询问说明密码被拒绝：删除保存的密码，交给用户并提供
/// 「记住密码」。
#[test]
fn a_saved_password_is_filled_once_and_dropped_when_rejected() {
    let target = "me@filled.passwords.test:2222";
    assert!(credentials::save_ssh(
        target,
        "me@filled.passwords.test",
        "s3cret"
    ));
    let passwords = Passwords::new(target, true);
    assert!(passwords.saved());

    let (question, answers) = asked("me", "filled.passwords.test");
    assert!(passwords.screen(question).is_none());
    assert_eq!(answers.try_recv().unwrap(), "s3cret");

    let (question, answers) = asked("me", "filled.passwords.test");
    let forwarded = passwords.screen(question).unwrap();
    assert!(forwarded.remember.is_some());
    assert!(answers.try_recv().is_err());
    assert!(credentials::find_ssh(target).is_none());
    assert!(!passwords.saved());
}

/// 连接目标改为指向其他用户或主机（`~/.ssh/config` 中的别名）：保存的密码不填入，也不删除。
#[test]
fn a_password_saved_for_another_login_is_not_sent() {
    let target = "alias.passwords.test";
    assert!(credentials::save_ssh(target, "me@old.example", "s3cret"));
    let passwords = Passwords::new(target, true);
    let (question, answers) = asked("me", "new.example");
    assert!(passwords.screen(question).unwrap().remember.is_some());
    assert!(answers.try_recv().is_err());
    assert!(credentials::find_ssh(target).is_some());
    credentials::forget_ssh(target);
}

/// 设置不允许记住密码时：不填入保存的密码，也不提供「记住密码」。其他请求原样交给用户。
#[test]
fn nothing_is_filled_or_offered_when_not_allowed() {
    let target = "off.passwords.test";
    assert!(credentials::save_ssh(
        target,
        "me@off.passwords.test",
        "s3cret"
    ));
    let passwords = Passwords::new(target, false);
    assert!(!passwords.saved());
    let (question, answers) = asked("me", "off.passwords.test");
    assert!(passwords.screen(question).unwrap().remember.is_none());
    assert!(answers.try_recv().is_err());
    credentials::forget_ssh(target);

    let (reply, _answers) = channel();
    let host_key = Question {
        prompt: Prompt::HostKey {
            host: "off.passwords.test".into(),
            key_type: "ED25519".into(),
            fingerprint: "SHA256:abc".into(),
        },
        reply,
        remember: None,
    };
    let allowed = Passwords::new(target, true);
    assert!(allowed.screen(host_key).unwrap().remember.is_none());
}
