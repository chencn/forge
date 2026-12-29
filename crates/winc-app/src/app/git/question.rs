//! `git`、`ssh` 在操作中的输入请求：登录凭据、私钥口令和主机密钥确认。
//!
//! 请求由 [`crate::askpass`] 从后台线程送达，通过表单对话框（[`FormKind::Question`]）答复。操作结束
//! 时关闭未答复的对话框；用户关闭对话框表示取消，该操作随后的失败不按错误提示。

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

use winc_i18n::t;

use super::form::FormKind;
use crate::app::NoticeKind;
use crate::app::lifecycle::notice::NoticeAction;
use crate::app::{App, Focus, TextField, UserEvent};
use crate::askpass::{CONFIRMED, InputKind, Listener, Prompt, Question, host_of};
use crate::winc::WindowProxy;
use winc_layout::DialogPart;

/// 询问对话框中的一行只读信息。
pub(crate) struct QuestionValue {
    /// 名称。
    pub label: &'static str,
    /// 内容。
    pub text: String,
    /// 是否使用等宽字体：指纹需要逐字符核对。
    pub mono: bool,
}

/// 询问对话框中的一个输入框。
pub(crate) struct QuestionInput {
    /// 名称。
    pub label: &'static str,
    /// 占位文字。
    pub placeholder: &'static str,
}

/// 询问对话框显示的内容。
pub(crate) struct QuestionView {
    /// 标题。
    pub title: String,
    /// 说明文字。
    pub message: Option<String>,
    /// 为说明文字保留的行数（行）。
    pub message_lines: usize,
    /// 只读信息。
    pub values: Vec<QuestionValue>,
    /// 输入框，顺序为 `name`、`password`。
    pub inputs: Vec<QuestionInput>,
    /// 主按钮的文字。
    pub confirm: &'static str,
    /// 记住答复的勾选框文字；请求不提供记住时不显示。
    pub remember: &'static str,
}

/// 无法识别的提示在有输入框时保留的行数（行）：较长的提示折行后通常不超过 3 行。
const OTHER_LINES: usize = 3;
/// 无法识别的提示在无输入框时保留的行数（行）。
///
/// 主要用于带其他已知名称的主机密钥说明：主机、指纹、各个已知名称和确认语各占一至两行。
const OTHER_CONFIRM_LINES: usize = 8;
/// 主机密钥说明保留的行数（行）：两种界面语言的说明在对话框宽度内都不超过 1 行。
const HOST_KEY_LINES: usize = 1;

impl QuestionView {
    /// 返回「转到提交号、分支或标签」对话框的内容：一个输入框。
    pub(super) fn go_to_revision() -> Self {
        Self {
            title: t!("git-go-to-title").to_owned(),
            message: None,
            message_lines: 0,
            values: Vec::new(),
            inputs: vec![QuestionInput {
                label: t!("git-go-to-label"),
                placeholder: t!("git-go-to-placeholder"),
            }],
            confirm: t!("git-go-to-button"),
            remember: "",
        }
    }

    /// 返回「新建标签」对话框的内容：提交 `at` 的提交号，名称和说明两个输入框。
    pub(super) fn new_tag(at: &str) -> Self {
        Self {
            title: t!("git-tag-new-title").to_owned(),
            message: None,
            message_lines: 0,
            values: vec![QuestionValue {
                label: t!("git-compare-commit"),
                text: super::log::short(at).to_owned(),
                mono: true,
            }],
            inputs: vec![
                QuestionInput {
                    label: t!("common-dialog-name"),
                    placeholder: "v1.0.0",
                },
                QuestionInput {
                    label: t!("git-tag-new-message"),
                    placeholder: t!("git-tag-new-message-placeholder"),
                },
            ],
            confirm: t!("git-form-create"),
            remember: "",
        }
    }

    /// 返回「与指定版本比较」对话框的内容：提交 `commit` 的提交号和一个输入框。
    pub(super) fn compare_revision(commit: &str) -> Self {
        Self {
            title: t!("git-compare-revision-title").to_owned(),
            message: None,
            message_lines: 0,
            values: vec![QuestionValue {
                label: t!("git-compare-commit"),
                text: commit.to_owned(),
                mono: true,
            }],
            inputs: vec![QuestionInput {
                label: t!("git-compare-with"),
                placeholder: t!("git-go-to-placeholder"),
            }],
            confirm: t!("git-compare-button"),
            remember: "",
        }
    }

    /// 返回给一组目录起名的对话框内容：一个输入框。
    pub(super) fn rename_group() -> Self {
        Self {
            title: t!("workspace-group-rename-title").to_owned(),
            message: None,
            message_lines: 0,
            values: Vec::new(),
            inputs: vec![QuestionInput {
                label: t!("workspace-group-rename-label"),
                placeholder: t!("workspace-group-rename-placeholder"),
            }],
            confirm: t!("workspace-group-rename-button"),
            remember: "",
        }
    }

    /// 返回手动添加仓库的对话框内容：一个路径输入框。
    pub(super) fn add_repository() -> Self {
        Self {
            title: t!("git-repository-add-title").to_owned(),
            message: None,
            message_lines: 0,
            values: Vec::new(),
            inputs: vec![QuestionInput {
                label: t!("git-repository-add-label"),
                placeholder: t!("git-repository-add-placeholder"),
            }],
            confirm: t!("git-repository-add-button"),
            remember: "",
        }
    }

    /// 返回添加远程仓库（`editing` 为 `None`）或修改其地址的对话框内容。
    pub(crate) fn remote(editing: Option<&str>) -> QuestionView {
        let input = |label, placeholder| QuestionInput { label, placeholder };
        let url = input(t!("git-remote-url"), t!("git-remote-url-placeholder"));
        match editing {
            Some(name) => QuestionView {
                title: t!("git-remote-edit-title").to_owned(),
                message: None,
                message_lines: 0,
                values: vec![QuestionValue {
                    label: t!("git-remote-name"),
                    text: name.to_owned(),
                    mono: false,
                }],
                inputs: vec![url],
                confirm: t!("git-remote-save-button"),
                remember: "",
            },
            None => QuestionView {
                title: t!("git-remote-add-title").to_owned(),
                message: None,
                message_lines: 0,
                values: Vec::new(),
                inputs: vec![input(t!("git-remote-name"), "origin"), url],
                confirm: t!("git-remote-add-button"),
                remember: "",
            },
        }
    }

    /// 返回连接远端主机的对话框内容：主机、端口和密钥文件。
    pub(crate) fn connect() -> QuestionView {
        let input = |label, placeholder| QuestionInput { label, placeholder };
        QuestionView {
            title: t!("workspace-remote-dialog-title").to_owned(),
            message: None,
            message_lines: 0,
            values: Vec::new(),
            inputs: vec![
                input(
                    t!("workspace-remote-dialog-host"),
                    t!("workspace-remote-dialog-host-placeholder"),
                ),
                input(t!("workspace-remote-dialog-port"), "22"),
                input(
                    t!("workspace-remote-dialog-key"),
                    t!("workspace-remote-dialog-key-placeholder"),
                ),
            ],
            confirm: t!("workspace-remote-dialog-connect"),
            remember: "",
        }
    }

    /// 返回 `prompt` 对应的对话框内容；`origin` 是提出请求的远端主机，排在只读信息的第一行。
    ///
    /// 远端主机上的命令提出的请求，答复会发到那台主机；提示的文字也由它给出，可以写成任何
    /// 样子。标明主机，用户才知道输入的内容交给了谁。
    pub(crate) fn of(prompt: &Prompt, origin: Option<&str>) -> QuestionView {
        let mut view = Self::of_prompt(prompt);
        if let Some(host) = origin {
            let from = QuestionValue {
                label: t!("git-question-origin"),
                text: host.to_owned(),
                mono: false,
            };
            view.values.insert(0, from);
        }
        view
    }

    /// 返回 `prompt` 本身对应的对话框内容。
    fn of_prompt(prompt: &Prompt) -> QuestionView {
        let value = |label, text: &str| QuestionValue {
            label,
            text: text.to_owned(),
            mono: false,
        };
        let input = |label| QuestionInput {
            label,
            placeholder: "",
        };
        let password = QuestionInput {
            label: t!("git-question-password"),
            placeholder: t!("git-question-password-placeholder"),
        };
        let base = QuestionView {
            title: String::new(),
            message: None,
            message_lines: 0,
            values: Vec::new(),
            inputs: Vec::new(),
            confirm: t!("git-question-sign-in-button"),
            remember: t!("git-question-remember"),
        };
        match prompt {
            Prompt::Username { server } => QuestionView {
                title: t!("git-question-sign-in", host = host_of(server)),
                values: vec![value(t!("git-question-server"), server)],
                inputs: vec![input(t!("git-question-username")), password],
                ..base
            },
            Prompt::Password { server, account } => QuestionView {
                title: t!("git-question-sign-in", host = host_of(server)),
                values: (account.iter())
                    .map(|account| value(t!("git-question-account"), account))
                    .chain([value(t!("git-question-server"), server)])
                    .collect(),
                inputs: vec![password],
                ..base
            },
            Prompt::SshPassword { account, host } => QuestionView {
                title: t!("git-question-sign-in", host = host.as_str()),
                values: vec![value(t!("git-question-account"), account)],
                inputs: vec![password],
                ..base
            },
            Prompt::Passphrase { key } => QuestionView {
                title: t!("git-question-unlock-key").to_owned(),
                values: vec![value(
                    t!("git-question-key"),
                    &winc_editor::display_path(Path::new(key), None),
                )],
                inputs: vec![input(t!("git-question-passphrase"))],
                confirm: t!("git-question-unlock-button"),
                remember: t!("git-question-remember-passphrase"),
                ..base
            },
            Prompt::HostKey {
                host,
                key_type,
                fingerprint,
            } => QuestionView {
                title: t!("git-question-host-key").to_owned(),
                message: Some(t!("git-question-host-key-message").to_owned()),
                message_lines: HOST_KEY_LINES,
                values: vec![
                    value(t!("git-question-host"), host),
                    value(t!("git-question-key-type"), key_type),
                    QuestionValue {
                        mono: true,
                        ..value(t!("git-question-fingerprint"), fingerprint)
                    },
                ],
                confirm: t!("git-question-connect-button"),
                ..base
            },
            Prompt::Other { text, input: kind } => {
                let confirmation = *kind == InputKind::None;
                QuestionView {
                    title: if confirmation {
                        t!("git-question-confirm")
                    } else {
                        t!("git-question-input")
                    }
                    .to_owned(),
                    message: Some(text.clone()),
                    message_lines: if confirmation {
                        OTHER_CONFIRM_LINES
                    } else {
                        OTHER_LINES
                    },
                    inputs: if confirmation {
                        Vec::new()
                    } else {
                        vec![input(t!("git-question-response"))]
                    },
                    confirm: t!("git-question-ok-button"),
                    ..base
                }
            }
        }
    }
}

/// 输入请求的来源：决定请求何时作废，以及用户取消后由谁提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Asker {
    /// 第几个 Git 操作。
    Git(u64),
    /// 到远端主机的连接。
    Remote,
}

/// 开始接收第 `id` 个操作的输入请求：写入 `questions` 并唤醒界面线程。
///
/// `remember` 表示设置允许记住密码；系统没有可用的凭据存储时不提供。在后台线程中调用。
pub(super) fn listen(
    proxy: WindowProxy,
    questions: Sender<(u64, Question)>,
    id: u64,
    remember: bool,
) -> Option<Listener> {
    Listener::bind(
        remember && crate::credentials::available(),
        move |question| {
            let _ = questions.send((id, question));
            let _ = proxy.send_event(UserEvent::GitQuestion);
        },
    )
}

/// 开始只提供已保存凭据的端点，用于无人值守的操作：输入请求一律按取消答复。
///
/// 在后台线程中调用。
pub(super) fn listen_unattended(remember: bool) -> Option<Listener> {
    (remember && crate::credentials::available())
        .then(|| Listener::bind(true, drop))
        .flatten()
}

/// 在后台线程中删除全部已保存的凭据。
pub(in crate::app) fn forget_credentials() {
    let _ = std::thread::Builder::new()
        .name("winc-credentials".into())
        .spawn(|| {
            crate::credentials::forget_all();
        });
}

impl App {
    /// 处理后台送达的输入请求；所属操作已结束的请求被丢弃，askpass 程序按取消处理。
    pub(in crate::app) fn poll_git_questions(&mut self) {
        while let Ok((id, question)) = self.git.branch.questions.1.try_recv() {
            if self.git.branch.running.is_some() && self.git.branch.started == id {
                self.open_git_question(id, question);
            }
        }
    }

    /// 答复第 `id` 个操作的输入请求：优先使用登录对话框中已填写的密码，否则打开对话框。
    ///
    /// `git` 依次请求用户名和密码，登录对话框一次收集两项，其中的密码用于答复紧随其后的密码请求。
    /// 已打开的表单被关闭，因为操作正在等待答复。无需输入的请求没有默认答复：键盘焦点不落在按钮上，
    /// 接受主机密钥必须由用户明确选择。
    pub(in crate::app) fn open_git_question(&mut self, id: u64, question: Question) {
        // 用户已取消过这个操作的询问：之后的询问同样按取消答复，不再弹出。
        if self.git.branch.declined.load(Ordering::Relaxed) {
            return;
        }
        self.open_question(Asker::Git(id), question);
    }

    /// 答复来自 `asker` 的输入请求，规则见 [`App::open_git_question`]。
    pub(in crate::app) fn open_question(&mut self, asker: Asker, question: Question) {
        let Question {
            prompt,
            reply,
            remember,
        } = question;
        // 只答复填写它的那个来源：Git 操作和远端连接各问各的，提示的文字来自对方的服务器。
        let stored = |(from, known, _): &mut (Asker, String, String)| {
            *from == asker && matches!(&prompt, Prompt::Password { server, .. } if known == server)
        };
        if let Some((_, _, password)) = self.git.branch.password.take_if(stored) {
            let _ = reply.send(password);
            return;
        }
        // 连接远端主机的对话框让位给询问，答复之后再回来（见 `connect_dialog_closed`）。
        if asker == Asker::Remote {
            self.connect_dialog_steps_aside();
            // 同一张卡片换了一页：旧的一页淡出，询问淡入。
            self.turn_card(crate::app::animation::Card::Dialog);
        }
        // 克隆的表单让位给询问，克隆继续进行：关闭正在等待的表单会取消它。
        if let Some(dialog) = &mut self.overlays.form_dialog
            && matches!(dialog.kind, FormKind::Clone(_))
        {
            dialog.running = None;
        }
        self.close_form_dialog();
        let (name, focus) = match &prompt {
            Prompt::Username { .. } => (TextField::default(), DialogPart::Branch),
            Prompt::Other {
                input: InputKind::Visible,
                ..
            } => (TextField::default(), DialogPart::Branch),
            prompt if prompt.is_confirmation() => (TextField::default(), DialogPart::Close),
            Prompt::Passphrase { .. }
            | Prompt::Password { .. }
            | Prompt::SshPassword { .. }
            | Prompt::Other { .. }
            | Prompt::HostKey { .. } => (TextField::masked(), DialogPart::Branch),
        };
        self.git.branch.asking = Some((asker, reply));
        // 登录密码默认不记住；同一次连接中勾选过的，再次询问时保持勾选。
        let checked = !matches!(prompt, Prompt::SshPassword { .. }) || self.remote_password_kept();
        let offered = remember.is_some();
        self.git.branch.remember = remember;
        // 远端仓库的操作提出的请求：答复会发到那台主机上，对话框标明它。
        let origin = match asker {
            Asker::Git(_) => (self.git.root.as_deref())
                .and_then(winc_backend::locate)
                .map(|at| at.target.as_str().to_owned()),
            Asker::Remote => None,
        };
        self.show_form_dialog(FormKind::Question(prompt, origin), name, focus);
        // 「记住密码」借用 `checkout` 一项：HTTP(S) 密码默认勾选，SSH 登录密码见 `checked`。
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.checkout = offered && checked;
        }
    }

    /// 当前的询问对话框是否提供「记住密码」。
    pub(in crate::app) fn question_remembers(&self) -> bool {
        let asking = (self.overlays.form_dialog.as_ref())
            .is_some_and(|dialog| matches!(dialog.kind, FormKind::Question(..)));
        asking && self.git.branch.remember.is_some()
    }

    /// 提交询问对话框。
    ///
    /// 登录对话框在密码为空时先把键盘焦点移到密码框，密码可能确实为空，再次提交时按空密码答复。
    pub(super) fn answer_git_question(&mut self) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let FormKind::Question(prompt, _) = &dialog.kind else {
            return;
        };
        let answer = if prompt.is_confirmation() {
            CONFIRMED.to_owned()
        } else {
            dialog.name.text().replace(['\r', '\n'], "")
        };
        if let Prompt::Username { server } = prompt {
            if dialog.second.text().is_empty() && dialog.focus == DialogPart::Branch {
                dialog.focus = DialogPart::Second;
                self.request_redraw();
                return;
            }
            let password = dialog.second.text().replace(['\r', '\n'], "");
            let asker = self.git.branch.asking.as_ref().map(|(asker, _)| *asker);
            self.git.branch.password = asker.map(|asker| (asker, server.clone(), password));
        }
        // 远程连接的登录密码：勾选「记住密码」时记下，连接成功后保存。
        let login = match (prompt, &self.git.branch.asking) {
            (Prompt::SshPassword { account, host }, Some((Asker::Remote, _))) => {
                Some(format!("{account}@{host}"))
            }
            _ => None,
        };
        let chosen = self.git.branch.remember.is_some() && dialog.checkout;
        if let Some(flag) = self.git.branch.remember.take() {
            flag.store(dialog.checkout, Ordering::Relaxed);
        }
        if let Some(login) = login {
            self.keep_remote_password(login, &answer, chosen);
        }
        let asker = self.git.branch.asking.take().map(|(asker, reply)| {
            let _ = reply.send(answer);
            asker
        });
        self.close_form_dialog();
        // 答复的是连接远端主机时的询问：连接仍在进行，回到连接的对话框。
        if asker == Some(Asker::Remote) {
            self.restore_connect_dialog();
        }
    }

    /// 关闭询问对话框时调用：尚未答复的请求按用户取消处理。
    ///
    /// 取消一次即取消整件事：`ssh` 在一次询问没有答复后会再问（口令默认问三次）。连接远端
    /// 主机时直接中止连接；Git 操作此后的询问不再弹出（见 [`App::open_git_question`]）。
    pub(super) fn decline_git_question(&mut self) {
        self.git.branch.remember = None;
        match self.git.branch.asking.take() {
            Some((Asker::Git(_), _)) => self.git.branch.declined.store(true, Ordering::Relaxed),
            Some((Asker::Remote, _)) => self.cancel_remote(),
            None => {}
        }
    }

    /// 第 `id` 个操作结束时调用：清除已填写的密码，关闭未答复的对话框，不按用户取消处理。
    pub(in crate::app) fn end_git_questions(&mut self, id: u64) {
        if self.git.branch.started == id {
            self.git.branch.password = None;
        }
        self.end_questions(Asker::Git(id));
    }

    /// 连接结束时调用：关闭未答复的对话框，不按用户取消处理。
    pub(in crate::app) fn end_remote_questions(&mut self) {
        (self.git.branch.password).take_if(|(asker, ..)| *asker == Asker::Remote);
        self.end_questions(Asker::Remote);
    }

    fn end_questions(&mut self, asker: Asker) {
        if self
            .git
            .branch
            .asking
            .as_ref()
            .is_some_and(|(at, _)| *at == asker)
        {
            self.git.branch.asking = None;
            self.git.branch.remember = None;
            self.close_form_dialog();
        }
    }

    /// 报告第 `id` 个操作在仓库 `root` 中失败：用户取消输入时提示已取消，否则显示 `message` 并
    /// 提供查看完整输出的按钮，因仓库的配置不可信而被拒绝时改为提供信任的按钮。
    pub(in crate::app) fn report_git_failure(
        &mut self,
        id: u64,
        root: Option<&Path>,
        what: &str,
        message: String,
    ) {
        let branch = &self.git.branch;
        if branch.started == id && branch.declined.swap(false, Ordering::Relaxed) {
            self.flash(t!("git-op-canceled", what = what));
        } else {
            let action = self
                .git_trust_action(root)
                .unwrap_or(NoticeAction::GitOutput);
            self.notify_with(NoticeKind::Error, message, action);
        }
    }

    /// 在只读标签中显示 Git 的输出记录；标签开着时内容实时更新（[`App::refresh_git_output`]）。
    pub(in crate::app) fn show_git_output(&mut self) {
        self.git.output_ready.store(true, Ordering::Relaxed);
        let (text, written) = winc_editor::git::output_snapshot();
        let shown = if text.is_empty() {
            t!("git-output-empty").to_owned()
        } else {
            text
        };
        let id = self.git.output_shown.map(|(id, _)| id);
        let id = self
            .editor
            .show_output_at(id, t!("git-output-title"), &shown);
        self.git.output_shown = Some((id, written));
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
        self.request_redraw();
    }

    /// 只通知打开了输出标签的窗口，界面读取记录前的多次写入共用一个事件。
    ///
    /// 测试中没有事件循环，不登记；测试直接调用 [`App::refresh_git_output`]。
    pub(crate) fn watch_git_output(&self) {
        if let Some(proxy) = self.link.proxy.clone() {
            let ready = std::sync::Arc::downgrade(&self.git.output_ready);
            winc_editor::git::on_output(move || {
                ready.upgrade().is_some_and(|ready| {
                    !ready.swap(false, Ordering::Relaxed)
                        || proxy.send_event(UserEvent::GitOutput).is_ok()
                })
            });
        }
    }

    /// 输出标签关闭或转为普通文档后停止接收通知。
    pub(super) fn stop_git_output(&mut self) {
        self.git.output_ready.store(false, Ordering::Relaxed);
        self.git.output_shown = None;
    }

    /// Git 输出的标签开着时，把新写入的内容接在末尾：命令一开始、输出每到一行都看得到，不用关掉
    /// 重开。
    ///
    /// 标签没开着时不做事；不抢焦点、不切换标签，正在看的位置不动。
    pub(in crate::app) fn refresh_git_output(&mut self) {
        let Some((id, previous)) = self.git.output_shown else {
            return;
        };
        self.git.output_ready.store(true, Ordering::Relaxed);
        let title = t!("git-output-title");
        // 标签里是「暂无输出」的说明，或者接不上（最早的内容已被丢弃）：整篇换掉。
        let (more, text, written) = match winc_editor::git::output_since(previous) {
            Some((more, written)) => (Some(more), String::new(), written),
            None => {
                let (text, written) = winc_editor::git::output_snapshot();
                (None, text, written)
            }
        };
        if written == previous {
            return;
        }
        if !self
            .editor
            .refresh_output_at(id, title, more.as_deref(), &text)
        {
            self.stop_git_output();
            return;
        }
        self.git.output_shown = Some((id, written));
        self.relayout();
        self.request_redraw();
    }

    /// 打开的目录不是仓库：已经找过、没有找到，也没有读取失败。提交视图据此给出初始化和克隆。
    pub(crate) fn git_no_repository(&self) -> bool {
        self.editor.root().is_some()
            && self.git.root.is_none()
            && self.git.problem.is_none()
            && !self.git_scanning()
    }
}
