//! 远程连接的 SSH 登录密码：经用户同意记住，下次连接时自动填入，被服务器拒绝后删除。
//!
//! 密码保存在系统的凭据存储中（[`crate::credentials`]），条目按连接目标区分，并记下保存时 `ssh`
//! 提示中的 `用户@主机`：目标改为指向其他主机或用户时不填入。主机密钥仍由 `ssh` 按 `known_hosts`
//! 核对，主机被冒充时 `ssh` 在发送密码之前中止连接。只在连接成功之后保存。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::app::App;
use crate::askpass::{Prompt, Question};
use crate::credentials;

/// 一次连接中 `ssh` 的输入请求的处理：自动填入保存的登录密码，或交给用户并提供「记住密码」。
pub(super) struct Passwords {
    /// 连接目标的写法（`Target::as_str`），即条目名。
    target: String,
    /// 是否允许记住密码：设置开着，并且系统有可用的凭据存储。
    enabled: bool,
    /// 本次登录是否已经自动填入过保存的密码。一次连接需要再次登录时由连接一方清除。
    pub(super) filled: Arc<AtomicBool>,
}

impl Passwords {
    /// 创建连接目标 `target` 的处理；`allowed` 表示设置允许记住密码。
    ///
    /// 检查系统的凭据存储是否可用（Linux 上经 D-Bus）：应在后台线程调用。
    pub(super) fn new(target: &str, allowed: bool) -> Self {
        Self {
            target: target.to_owned(),
            enabled: allowed && credentials::available(),
            filled: Arc::default(),
        }
    }

    /// 是否保存着这个目标的登录密码。访问系统的凭据存储：应在后台线程调用。
    pub(super) fn saved(&self) -> bool {
        self.enabled && credentials::find_ssh(&self.target).is_some()
    }

    /// 处理一次输入请求：已用保存的密码答复时返回 `None`，否则返回交给用户的请求。
    ///
    /// 每次登录只自动填入一次：填入后 `ssh` 再次询问，说明服务器拒绝了这个密码，删除保存的
    /// 密码后交给用户。交给用户的登录密码请求提供「记住密码」（[`Question::remember`]）。访问
    /// 系统的凭据存储：在接收请求的后台线程上调用。
    pub(super) fn screen(&self, mut question: Question) -> Option<Question> {
        let Prompt::SshPassword { account, host } = &question.prompt else {
            return Some(question);
        };
        if !self.enabled {
            return Some(question);
        }
        let login = format!("{account}@{host}");
        if self.filled.load(Ordering::Relaxed) {
            credentials::forget_ssh(&self.target);
        } else if let Some(saved) =
            credentials::find_ssh(&self.target).filter(|saved| saved.username == login)
        {
            self.filled.store(true, Ordering::Relaxed);
            let _ = question.reply.send(saved.password);
            return None;
        }
        question.remember = Some(Arc::new(AtomicBool::new(false)));
        Some(question)
    }
}

/// 在后台线程中保存连接目标 `target` 的登录密码 `password`；`login` 是 `ssh` 提示中的
/// `用户@主机`。
fn save(target: String, login: String, password: String) {
    spawn(move || {
        credentials::save_ssh(&target, &login, &password);
    });
}

/// 在后台线程中删除全部已保存的 SSH 登录密码（关闭「记住 SSH 密码」时）。
pub(in crate::app) fn forget_all() {
    spawn(|| {
        credentials::forget_all_ssh();
    });
}

fn spawn(task: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("winc-credentials".into())
        .spawn(task);
}

impl App {
    /// 用户在远程连接的询问中答复了登录密码：`login` 是提示中的 `用户@主机`，`chosen` 表示勾选
    /// 了「记住密码」。勾选时记下密码，连接成功后保存；否则不保存。
    pub(in crate::app) fn keep_remote_password(
        &mut self,
        login: String,
        password: &str,
        chosen: bool,
    ) {
        self.remote.password = chosen.then(|| (login, password.to_owned()));
    }

    /// 本次连接中是否已勾选「记住密码」：再次询问登录密码时保持勾选。
    pub(in crate::app) fn remote_password_kept(&self) -> bool {
        self.remote.password.is_some()
    }

    /// 连接结束时调用：成功（`connected`）时保存用户选择记住的登录密码，否则丢弃。
    pub(in crate::app) fn settle_remote_password(&mut self, target: &str, connected: bool) {
        if let Some((login, password)) = self.remote.password.take()
            && connected
        {
            save(target.to_owned(), login, password);
        }
    }
}

#[cfg(test)]
mod tests;
