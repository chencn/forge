//! 提示条：编辑区右上角的提示、状态栏的临时消息，以及提示条上的按钮。
//!
//! 右上角的提示按栈排列（见 [`stack`]）：多条提示同时显示，各自到期；正在进行的事情以来源
//! （[`NoticeKey`]）显示常驻的提示，由来源更新和撤下。显示过的提示可在快速打开面板中查看（见
//! `history`）。

use std::borrow::Cow;

use winc_i18n::t;

use super::*;

mod history;
pub(in crate::app) mod stack;

use stack::Posted;
pub use stack::{Logged, Notice, NoticeKey, Notices};

/// 提示条上的可用操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeButton {
    /// 首个操作。
    Primary,
    /// 第二个操作。
    Secondary,
    /// 移动服务器选项。
    MoveOptions,
}

/// 点击提示条按钮后执行的操作。
#[derive(Debug, Clone, PartialEq)]
pub enum NoticeAction {
    /// 打开配置文件并定位到问题所在的行列。
    OpenConfig(PathBuf, usize, usize, Option<String>),
    /// 查看服务器日志或重新启动该服务器。
    LspFailure {
        key: crate::app::lsp::ServerKey,
        wake: u64,
    },
    /// 启用提示中列出的服务器。
    EnableLsp(crate::app::lsp::ServerKey),
    /// 在目标主机的终端中安装语言服务器。
    InstallLsp {
        install: Box<crate::app::lsp::Install>,
        label: String,
        enable_terminal: bool,
    },
    /// 「查看输出」：在只读标签中打开格式化工具的完整输出。
    ShowOutput(String),
    /// 「安装方法」：在只读标签中打开各个格式化工具的安装说明。
    ///
    /// `dir` 是文件所在的目录。
    Install { tools: Vec<String>, dir: PathBuf },
    /// 「去设置」：打开设置的格式化一页，在那里指定工具命令。
    FormatSettings,
    /// 「查看输出」：在只读标签中打开 Git 操作的输出。
    GitOutput,
    /// 「信任此仓库…」：操作因这个仓库的配置不可信而被拒绝，再次询问是否信任。
    TrustGitRepository(PathBuf),
    /// 「建立索引」：为本地大型仓库运行 `git commit-graph write` 以加速日志加载。
    WriteCommitGraph(PathBuf),
    /// 「取消」：取消正在后台进行的 Git `commit-graph` 索引建立。
    CancelCommitGraph,
    /// 「重新连接」：重新连接远端主机并回到其上的目录。
    Reconnect(PathBuf),
    /// 查看连接失败时收到的诊断。
    ConnectionError(String),
    /// 「手动导入…」：选择手动下载好的远端服务程序（参数为目标系统，如 `Linux-x86_64`）。
    ImportRemoteServer(String),
    /// 「取消」：取消正在进行的到远端主机的连接。
    CancelConnect,
    /// 「取消」：取消文件树里正在进行的复制。
    CancelCopy,
    /// 在系统文件管理器中显示这个路径，如刚下载到本机的文件。
    Reveal(PathBuf),
    /// 「以管理员身份重试…」：保存被系统拒绝的文档，经系统的授权对话框再保存一次。
    SaveAsAdmin(DocumentId),
    /// 「查看更新日志」：在阅读标签中打开上次运行的版本（没有记录时为 `None`）之后的各版。
    ReleaseNotes(Option<String>),
    /// 「打开项目」：打开该项目文件。
    OpenProject(PathBuf),
    /// 「打开设置」：在设置中显示 `Ctrl` 与这个字符的组合归 Vim 还是编辑器的一行。
    VimKey(char),
    /// 「打开设置」：在设置中定位到该设置项。
    ShowSetting(Setting),
    /// 「新建终端」：用于只对新终端生效的设置。
    NewTerminal,
    /// 「安装方法」：在浏览器中打开插件为需要的程序给出的 `https://` 页面。
    OpenUrl(String),
    /// 「允许」：允许当前项目开启用户已关闭的插件；实例只在这轮请求中有效。
    AllowProjectPlugin(std::sync::Arc<crate::app::plugins::ProjectPluginPrompt>),
    /// 「允许」：授予开发中的插件新声明的权限。
    GrantPluginPermissions(std::sync::Arc<crate::app::plugins::PermissionPrompt>),
    /// 「查看输出」：在只读标签中打开该插件后台命令的输出记录，参数为插件标识。
    PluginLog(String),
    /// 「查看跳过项」：在只读标签中打开导入快捷键时跳过的项列表。
    ShowSkippedKeymap(String),
    /// 将已脱离进程的页面恢复文本打开为未命名文档。
    RecoverPage(DocumentId),
    /// 仅确认指定视图当前待恢复的版本。
    RevertAnnotations(DocumentId, u64, u64),
    /// 「打开设置」：打开插件设置页并定位到该设置，参数为插件标识和设置的键。
    ShowPluginSetting(Box<(String, String)>),
    /// 「安装」：安装提供语言服务器或调试适配器的官方插件，参数为插件标识。
    InstallLanguagePlugin(&'static str),
    /// 「安装」：运行插件为需要的程序给出的安装命令，参数为命令的完整标识和 `https://` 页面。
    /// 有页面时第二个按钮在浏览器中打开它。
    InstallRequired {
        command: String,
        url: Option<String>,
    },
}

/// 提示的种类，决定提示条左侧的图标和颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoticeKind {
    /// 说明情况，不需要处理。
    Info,
    /// 操作完成。
    Done,
    /// 需要用户注意或处理，但操作没有失败。
    #[default]
    Warning,
    /// 操作失败。
    Error,
}

impl NoticeAction {
    /// 是否这条提示说明的事情正在进行：提示条上显示转动的图标，而不是提醒图标。
    pub fn in_progress(&self) -> bool {
        matches!(
            self,
            NoticeAction::CancelConnect
                | NoticeAction::CancelCopy
                | NoticeAction::CancelCommitGraph
        )
    }

    /// 第二个按钮的文字，没有此按钮时返回空值。
    pub(crate) fn secondary_label(&self) -> Option<&'static str> {
        match self {
            Self::LspFailure { .. } => Some(t!("lsp-retry")),
            Self::OpenConfig(..) => Some(t!("config-details")),
            Self::InstallRequired { url: Some(_), .. } => Some(t!("workspace-notice-install")),
            _ => None,
        }
    }

    /// 按钮上显示的文字。
    pub fn label(&self) -> &str {
        match self {
            NoticeAction::LspFailure { .. } => t!("lsp-show-log"),
            NoticeAction::OpenConfig(..) => t!("config-open"),
            NoticeAction::RevertAnnotations(..) => t!("plugin-ink-revert"),
            NoticeAction::RecoverPage(_) => t!("plugin-page-open-recovery"),
            NoticeAction::EnableLsp(_) => t!("lsp-enable"),
            NoticeAction::InstallLsp { label, .. } => label,
            NoticeAction::ShowOutput(_) | NoticeAction::GitOutput | NoticeAction::PluginLog(_) => {
                t!("workspace-notice-show-output")
            }
            NoticeAction::ShowSkippedKeymap(_) => t!("settings-keys-view-skipped"),
            NoticeAction::InstallRequired { .. } | NoticeAction::InstallLanguagePlugin(_) => {
                t!("settings-plugin-required-install")
            }
            NoticeAction::Install { .. } | NoticeAction::OpenUrl(_) => {
                t!("workspace-notice-install")
            }
            NoticeAction::FormatSettings
            | NoticeAction::VimKey(_)
            | NoticeAction::ShowSetting(_)
            | NoticeAction::ShowPluginSetting(_) => {
                t!("workspace-notice-open-settings")
            }
            NoticeAction::Reconnect(_) => t!("workspace-notice-reconnect"),
            NoticeAction::ConnectionError(_) => t!("common-dialog-error-details"),
            NoticeAction::ImportRemoteServer(_) => t!("workspace-remote-import-action"),
            NoticeAction::CancelConnect
            | NoticeAction::CancelCopy
            | NoticeAction::CancelCommitGraph => t!("workspace-notice-cancel"),
            NoticeAction::ReleaseNotes(_) => t!("workspace-notice-release-notes"),
            NoticeAction::Reveal(_) => crate::system::reveal_label(),
            NoticeAction::SaveAsAdmin(_) => t!("workspace-save-admin"),
            NoticeAction::OpenProject(_) => t!("workspace-notice-open-project"),
            NoticeAction::TrustGitRepository(_) => t!("workspace-notice-trust-repository"),
            NoticeAction::WriteCommitGraph(_) => t!("git-commit-graph-build"),
            NoticeAction::NewTerminal => t!("cmd-new-terminal"),
            NoticeAction::GrantPluginPermissions(_) | NoticeAction::AllowProjectPlugin(_) => {
                t!("settings-plugin-allow")
            }
        }
    }
}

/// 状态栏消息（由 [`App::flash`] 设置）至少显示的时间（4 秒）。
pub(in crate::app) const FLASH_DURATION: Duration = Duration::from_secs(4);

/// 状态栏消息最长显示的时间（10 秒）：再长的消息也不长时间占用状态栏。
const FLASH_LONGEST: Duration = Duration::from_secs(10);

/// 状态栏消息中每个非 ASCII 字符（汉字）所需的阅读时间（200 毫秒）。
///
/// 按常见的中文阅读速度（每秒约 5 字）估算；ASCII 字符按英文的阅读速度（每秒约 15 个字母）
/// 估算，见 [`FLASH_PER_ASCII`]。
const FLASH_PER_CHAR: Duration = Duration::from_millis(200);

/// 状态栏消息中每个 ASCII 字符所需的阅读时间（70 毫秒，每秒约 15 个字母）。
const FLASH_PER_ASCII: Duration = Duration::from_millis(70);

/// 编辑区右上角提示条显示的时间（5 秒）。
const NOTICE_DURATION: Duration = Duration::from_secs(5);

/// 带按钮的提示条显示的时间（10 秒）；比普通提示更长，便于用户来得及点击。
const NOTICE_ACTION_DURATION: Duration = Duration::from_secs(10);

impl App {
    /// 在状态栏显示一条临时消息，用于操作结果和一般提示；显示时间见 [`flash_duration`]。
    ///
    /// 隐藏状态栏时改用右上角的提示（[`App::notify`]），否则这条消息看不到。
    pub(crate) fn flash(&mut self, message: impl Into<String>) {
        if !self.status_bar_shown() {
            self.post_notice(Posted {
                key: Some(NoticeKey::Flash),
                kind: NoticeKind::Info,
                text: message.into(),
                detail: None,
                action: None,
                life: Some(NOTICE_DURATION),
            });
            return;
        }
        let message = message.into();
        self.status.until = Some(Instant::now() + flash_duration(&message));
        self.status.message = Some(message);
        self.request_redraw();
    }

    /// 返回状态栏左侧显示的消息：等待两段组合键的第二段时显示其提示，其次是临时消息，最后是
    /// 正在进行的事情（格式化、发送请求）。
    ///
    /// 组合键和正在进行的事情由各自的状态决定，结束时消息随之消失，不会被临时消息覆盖后丢失。
    pub(crate) fn status_text(&self) -> Option<Cow<'_, str>> {
        if let Some(hint) = self.chord_hint() {
            return Some(Cow::Owned(hint));
        }
        // 就地重命名期间显示确认与取消的按键，确认之后显示正在等待服务器应答。
        if let Some(committed) = self.lsp_rename_state() {
            return Some(Cow::Borrowed(match committed {
                true => t!("lsp-renaming"),
                false => t!("lsp-rename-hint"),
            }));
        }
        if let Some(message) = &self.status.message {
            return Some(Cow::Borrowed(message));
        }
        let busy = (self.format_in_progress())
            .or_else(|| self.http_busy().then(|| t!("editor-http-sending")));
        busy.map(Cow::Borrowed)
    }

    /// 清除 [`App::flash`] 显示的消息：状态已经变化，消息不再成立时调用。
    ///
    /// 隐藏状态栏时消息显示在提示条上，收起这一条提示。
    pub(crate) fn clear_flash(&mut self) {
        self.status.message = None;
        self.status.until = None;
        self.dismiss_notice(NoticeKey::Flash);
        self.request_redraw();
    }

    /// 在编辑区右上角显示一条 `kind` 种类的提示，显示时间为 [`NOTICE_DURATION`]，用于出错、
    /// 冲突、未保存等需要用户注意的情况。
    ///
    /// 出错消息统一写成「无法……：原因」。
    pub(crate) fn notify(&mut self, kind: NoticeKind, message: impl Into<String>) {
        self.post_notice(Posted {
            key: None,
            kind,
            text: message.into(),
            detail: None,
            action: None,
            life: Some(NOTICE_DURATION),
        });
    }

    /// 返回 `shown`，即系统的提示框或面板是否弹出了。
    ///
    /// 没有弹出（窗口上已有别的提示框或面板）时提示用户先关闭它，
    /// 否则这次操作既不执行也不说明原因。
    pub(in crate::app) fn dialog_shown(&mut self, shown: bool) -> bool {
        if !shown {
            self.flash(t!("common-close-dialog-first"));
        }
        shown
    }

    /// 显示带一个按钮的提示（例如「查看输出」），显示时间为 [`NOTICE_ACTION_DURATION`]。
    pub(in crate::app) fn notify_with(
        &mut self,
        kind: NoticeKind,
        message: impl Into<String>,
        action: NoticeAction,
    ) {
        self.post_notice(Posted {
            key: None,
            kind,
            text: message.into(),
            detail: None,
            action: Some(action),
            life: Some(NOTICE_ACTION_DURATION),
        });
    }

    /// 显示带一个按钮的提示，消息下方以次要文字显示一行说明 `detail`，例如操作的风险；显示时间
    /// 为 [`NOTICE_ACTION_DURATION`]。
    pub(in crate::app) fn notify_detailed(
        &mut self,
        kind: NoticeKind,
        message: impl Into<String>,
        detail: impl Into<String>,
        action: NoticeAction,
    ) {
        self.post_notice(Posted {
            key: None,
            kind,
            text: message.into(),
            detail: Some(detail.into()),
            action: Some(action),
            life: Some(NOTICE_ACTION_DURATION),
        });
    }

    /// 显示提示，`detail` 是消息下方的次要文字，`action` 是提示条上的按钮。有按钮时显示时间为
    /// [`NOTICE_ACTION_DURATION`]，否则为 [`NOTICE_DURATION`]。
    pub(in crate::app) fn notify_optional(
        &mut self,
        kind: NoticeKind,
        message: impl Into<String>,
        detail: Option<String>,
        action: Option<NoticeAction>,
    ) {
        let life = match action {
            Some(_) => NOTICE_ACTION_DURATION,
            None => NOTICE_DURATION,
        };
        self.post_notice(Posted {
            key: None,
            kind,
            text: message.into(),
            detail,
            action,
            life: Some(life),
        });
    }

    /// 显示来源为 `key`、带一个按钮的常驻提示：用于正在进行、不知道何时结束的事情。
    ///
    /// 该来源已有提示时原地替换文字和按钮；结束时由来源用 [`App::dismiss_notice`] 收起。
    pub(in crate::app) fn pin_notice(
        &mut self,
        key: NoticeKey,
        message: impl Into<String>,
        action: NoticeAction,
    ) {
        self.post_notice(Posted {
            key: Some(key),
            kind: NoticeKind::Info,
            text: message.into(),
            detail: None,
            action: Some(action),
            life: None,
        });
    }

    /// 收起来源为 `key` 的提示；没有该来源的提示时不做任何事。
    pub(in crate::app) fn dismiss_notice(&mut self, key: NoticeKey) {
        let clock = self.clock(POPUP_OUT);
        if self.notices.dismiss(key, clock) {
            self.request_redraw();
        }
    }

    /// 收起按钮为 `action` 的提示：按钮要做的事已经由别处做了，提示不再需要。
    pub(in crate::app) fn dismiss_notices_with(&mut self, action: &NoticeAction) {
        let clock = self.clock(POPUP_OUT);
        if self.notices.dismiss_action(action, clock) {
            self.request_redraw();
        }
    }

    /// 收起编号为 `id` 的提示（点击提示条上的关闭按钮）。
    pub(in crate::app) fn close_notice(&mut self, id: u64) {
        let clock = self.clock(POPUP_OUT);
        if self.notices.close(id, clock) {
            self.request_redraw();
        }
    }

    /// 显示提示 `posted`，返回提示的编号。
    fn post_notice(&mut self, posted: Posted) -> u64 {
        let enter = self.clock(POPUP_IN);
        let leave = self.clock(POPUP_OUT);
        let id = self.notices.post(posted, Instant::now(), enter, leave);
        self.request_redraw();
        id
    }

    /// 执行最新一条提示上按钮对应的操作（测试中代替点击）。
    #[cfg(all(test, unix))]
    pub(crate) fn run_top_notice_action(&mut self) {
        if let Some(id) = self.notices.top().map(|notice| notice.id) {
            self.run_notice_action(id);
        }
    }

    /// 处理提示的到期：指针停在提示上时推迟到期，到期的提示原地淡出；返回下一次到期的时刻。
    pub(in crate::app) fn notice_tick(&mut self, now: Instant) -> Option<Instant> {
        if matches!(
            self.pointer.hover,
            Hover::Notice(_) | Hover::NoticeButton(..) | Hover::NoticeClose(_)
        ) {
            self.notices.hold(now);
        }
        // 创建动画时钟会查询窗口所在显示器的刷新率，只在有提示到期时查询。
        let due = self.notices.next_due()?;
        if now < due {
            return Some(due);
        }
        let clock = self.clock(POPUP_OUT);
        if self.notices.expire(now, clock) {
            self.request_redraw();
        }
        self.notices.next_due()
    }

    /// 执行编号为 `id` 的提示上按钮对应的操作，并收起该提示。
    pub(in crate::app) fn run_notice_action(&mut self, id: u64) {
        if let Some(action) = self.notices.take_action(id) {
            self.perform_notice_action(action);
        }
    }

    pub(in crate::app) fn secondary_notice_action(&mut self, id: u64) {
        let Some(card) = self.notices.cards().iter().find(|c| c.id == id && c.live()) else {
            return;
        };
        match &card.action {
            Some(NoticeAction::LspFailure { key, wake }) => {
                let (key, wake) = (key.clone(), *wake);
                self.close_notice(id);
                self.lsp_failure_action(&key, wake, true);
            }
            Some(NoticeAction::OpenConfig(..)) => self.show_config_problems(),
            Some(NoticeAction::InstallRequired { url: Some(url), .. }) => {
                let url = url.clone();
                self.perform_notice_action(NoticeAction::OpenUrl(url));
            }
            _ => {}
        }
        self.request_redraw();
    }

    /// 在编辑器的只读标签页中打开输出文本；在独立设置窗口中触发时转发到编辑窗口。
    pub(crate) fn show_output_tab(&mut self, title: &str, text: &str) {
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::Output(
                title.to_owned(),
                text.to_owned(),
            ));
            return;
        }
        self.close_settings();
        self.editor.show_output(title, text);
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
    }

    /// 执行提示上的按钮 `action` 对应的操作。
    pub(in crate::app) fn perform_notice_action(&mut self, action: NoticeAction) {
        match action {
            NoticeAction::LspFailure { key, wake } => self.lsp_failure_action(&key, wake, false),
            NoticeAction::OpenConfig(target, line, column, _) => {
                self.open_config_problem(&target, line, column, None);
            }
            NoticeAction::EnableLsp(key) => self.enable_lsp(key),
            NoticeAction::InstallLsp {
                install,
                enable_terminal,
                ..
            } => self.install_offered_lsp(*install, enable_terminal),
            NoticeAction::ShowOutput(text) => {
                self.show_output_tab(t!("workspace-format-output-title"), &text);
            }
            NoticeAction::ShowSkippedKeymap(text) => {
                self.show_output_tab(t!("settings-keys-skipped-title"), &text);
            }
            NoticeAction::Install { tools, dir } => self.show_install_guide(&tools, &dir),
            NoticeAction::OpenUrl(url) => {
                if let Err(e) = crate::system::open_url(&url) {
                    let error = e.to_string();
                    self.notify(
                        NoticeKind::Error,
                        t!("settings-link-open-failed", error = error),
                    );
                }
            }
            NoticeAction::FormatSettings => {
                self.open_settings();
                self.settings_show_page(SettingsPage::Format);
            }
            NoticeAction::GitOutput => self.show_git_output(),
            NoticeAction::TrustGitRepository(root) => self.review_git_trust(&root),
            NoticeAction::WriteCommitGraph(root) => self.build_git_commit_graph(root),
            NoticeAction::CancelCommitGraph => self.cancel_git_commit_graph(),
            NoticeAction::Reconnect(folder) => {
                self.reopen_remote(&folder);
            }
            NoticeAction::ConnectionError(error) => self.show_connection_error(error),
            NoticeAction::ImportRemoteServer(system) => {
                self.pick(crate::app::Pick::RemoteServer(system));
            }
            NoticeAction::CancelConnect => self.cancel_remote(),
            NoticeAction::CancelCopy => self.cancel_copies(),
            NoticeAction::Reveal(path) => self.reveal_in_file_manager(&path),
            NoticeAction::SaveAsAdmin(id) => self.save_as_admin(id),
            NoticeAction::ReleaseNotes(previous) => {
                self.open_release_notes(crate::release_notes::Scope::Since(previous));
            }
            NoticeAction::OpenProject(file) => self.open_project_file(&file),
            NoticeAction::VimKey(c) => self.show_setting(Setting::VimKey(c)),
            NoticeAction::ShowSetting(setting) => self.show_setting(setting),
            NoticeAction::InstallLanguagePlugin(id) => self.install_language_plugin(id, false),
            NoticeAction::NewTerminal => self.new_terminal_tab(),
            NoticeAction::AllowProjectPlugin(prompt) => self.accept_project_plugin_prompt(prompt),
            NoticeAction::GrantPluginPermissions(grant) => self.grant_plugin_permissions(grant),
            NoticeAction::RevertAnnotations(doc, view, nonce) => {
                self.confirm_revert(doc, view, nonce)
            }
            NoticeAction::RecoverPage(id) => {
                if let Some(text) = self.plugin_page(id).and_then(|page| page.recovery_text()) {
                    self.new_file_with_text(text, None);
                }
            }
            NoticeAction::PluginLog(plugin) => self.show_plugin_log(&plugin),
            NoticeAction::ShowPluginSetting(setting) => {
                let (plugin, key) = *setting;
                self.show_plugin_setting(&plugin, &key);
            }
            NoticeAction::InstallRequired { command, .. } => self.run_install_command(&command),
        }
        self.request_redraw();
    }
}

/// 返回状态栏消息 `message` 显示的时间：按阅读所需的时间计，不短于 [`FLASH_DURATION`]，
/// 不长于 [`FLASH_LONGEST`]。
fn flash_duration(message: &str) -> Duration {
    let reading: Duration = (message.chars())
        .map(|c| {
            if c.is_ascii() {
                FLASH_PER_ASCII
            } else {
                FLASH_PER_CHAR
            }
        })
        .sum();
    reading.clamp(FLASH_DURATION, FLASH_LONGEST)
}

/// 一条提示在本帧的位置，绘制时记录。
#[derive(Debug, Clone, Copy)]
pub(crate) struct NoticeHit {
    /// 提示的编号。
    pub(crate) id: u64,
    /// 提示条的矩形。
    pub(crate) card: Rect,
    /// 按钮的矩形；没有按钮时为 `None`。
    pub(crate) button: Option<Rect>,
    /// 第二个按钮的点击区域。
    pub(crate) secondary: Option<Rect>,
    /// 移动服务器选项按钮的点击区域。
    pub(crate) fix: Option<Rect>,
    /// 关闭按钮的矩形；正在进行的事情的提示没有关闭按钮，为 `None`。
    pub(crate) close: Option<Rect>,
}
