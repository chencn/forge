//! 读取 GitHub 仓库说明时使用的令牌：查找来源、本次运行内的缓存，以及插件页中的
//! 「GitHub 令牌」一项。
//!
//! 来源依次为在「GitHub 令牌」中保存到系统凭据存储的令牌，环境变量 `GH_TOKEN`、`GITHUB_TOKEN`，
//! 以及已登录的 GitHub CLI（`gh auth token`），取第一个找到的。查找只在发出请求的后台线程中
//! 进行，结果缓存到本次运行结束或令牌设置改变为止。令牌只用于仓库说明请求，不传给索引或插件。

use std::io::{BufRead, Read};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::*;
use crate::app::plugins::secrets::{DOTS, SecretState, SecretsDone, note_secret_change};
use crate::credentials;

/// 读取令牌的环境变量，按先后顺序。
const ENV_NAMES: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];

/// 等待 `gh auth token` 结束的上限。
const GH_TIMEOUT: Duration = Duration::from_secs(3);

/// `gh auth token` 结束后等待读完输出的最短时间。
const GH_OUTPUT_GRACE: Duration = Duration::from_millis(200);

/// 令牌的长度上限（字节）。
const MAX_TOKEN_BYTES: usize = 1024;

/// 访问 GitHub 接口的令牌。调试输出中不显示内容。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(")?;
        f.write_str(DOTS)?;
        f.write_str(")")
    }
}

impl Token {
    /// 去掉首尾空白后的 `raw` 作为令牌。
    ///
    /// 为空、过长或含有字母、数字和 `-_.~+/=` 以外的字符时返回 `None`：令牌要写进请求头，
    /// 换行符等字符会改变请求的含义。
    pub(crate) fn new(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-_.~+/=".contains(&b);
        (!raw.is_empty() && raw.len() <= MAX_TOKEN_BYTES && raw.bytes().all(allowed))
            .then(|| Self(raw.to_owned()))
    }

    /// 令牌的内容。
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

/// 找出令牌：`env` 读取环境变量，`gh` 运行 GitHub CLI，`stored` 读取系统凭据存储。
///
/// 依次查找 `stored`、`env` 和 `gh`，前面的来源找到有效的令牌时，后面的来源不再查找。
pub(crate) fn resolve(
    env: impl Fn(&str) -> Option<String>,
    gh: impl FnOnce() -> Option<String>,
    stored: impl FnOnce() -> Option<String>,
) -> Option<Token> {
    let valid = |raw: Option<String>| raw.as_deref().and_then(Token::new);
    valid(stored())
        .or_else(|| ENV_NAMES.iter().find_map(|name| valid(env(name))))
        .or_else(|| valid(gh()))
}

/// 本次运行中查到的令牌。
struct Cache {
    /// 查到的令牌。外层为 `None` 表示尚未查找或需要重新查找。
    token: Option<Option<Token>>,
    /// 每次丢弃缓存时加一。查找结束时与开始时不同，说明令牌设置在查找期间改变，结果不缓存。
    generation: u64,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    token: None,
    generation: 0,
});

/// 查找令牌期间持有，同时发出的请求等待同一次查找的结果。
static RESOLVING: Mutex<()> = Mutex::new(());

/// 返回当前的令牌，首次调用或令牌设置改变后重新查找。
///
/// 可能运行 `gh` 并访问系统的凭据存储：只在后台线程调用。查找期间不持有缓存的锁，凭据线程
/// 丢弃缓存时无需等待。
pub(crate) fn current() -> Option<Token> {
    let _resolving = RESOLVING.lock().unwrap_or_else(PoisonError::into_inner);
    let generation = {
        let cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(token) = &cache.token {
            return token.clone();
        }
        cache.generation
    };
    let token = resolve(
        |name| std::env::var(name).ok(),
        gh_auth_token,
        credentials::find_github_token,
    );
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.generation == generation {
        cache.token = Some(token.clone());
    }
    token
}

/// 丢弃缓存的令牌，下次请求时重新查找。在凭据线程写入或删除令牌之后调用。
fn forget_cached() {
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.token = None;
    cache.generation += 1;
}

/// 运行 `gh auth token` 读取 GitHub CLI 已登录账号的令牌。
///
/// 不在终端中询问，不检查新版本。没有安装、没有登录、以失败结束或超过 [`GH_TIMEOUT`] 时返回
/// `None`，超时的进程被结束。
fn gh_auth_token() -> Option<String> {
    let mut command = crate::web::command("gh");
    command
        .args(["auth", "token", "--hostname", "github.com"])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    // 另起线程读输出的第一行，即令牌：输出超过管道的容量时，进程等不到有人读就不会结束。
    let (send, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut line = std::io::BufReader::new(stdout).take(MAX_TOKEN_BYTES as u64 + 2);
        let _ = send.send(line.read_until(b'\n', &mut bytes).map(|_| bytes));
    });
    let deadline = Instant::now() + GH_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    // `gh` 启动的子进程可能继承输出管道，在 `gh` 结束后仍不关闭：没有读到完整的一行时，读取
    // 同样以时限为止，读取线程留到管道关闭时自行结束。
    let wait = deadline.saturating_duration_since(Instant::now());
    let output = output.recv_timeout(wait.max(GH_OUTPUT_GRACE)).ok()?.ok()?;
    status.success().then(|| String::from_utf8(output).ok())?
}

impl App {
    /// 返回保存在系统凭据存储中的 GitHub 令牌的状态。
    pub(crate) fn github_token_state(&self) -> SecretState {
        self.plugin_runtime.secrets.github_state()
    }

    /// 插件页中「GitHub 令牌」一项显示的文字：已保存时为固定的圆点，否则为空。
    pub(crate) fn github_token_text(&self) -> String {
        let set = self.github_token_state() == SecretState::Set;
        if set { DOTS } else { "" }.to_owned()
    }

    /// 「GitHub 令牌」一项为空时显示的提示文字。
    pub(crate) fn github_token_placeholder(&self) -> &'static str {
        let editing = matches!(&self.settings.editing, Some((s, _)) if *s == Setting::GithubToken);
        match self.github_token_state() {
            SecretState::Unavailable => t!("settings-plugin-secret-unavailable"),
            SecretState::Set if editing => DOTS,
            _ => t!("settings-plugin-secret-not-set"),
        }
    }

    /// 设置项 `row` 是否可以编辑：插件设置按插件的状态，系统凭据存储不可用时「GitHub 令牌」
    /// 不可编辑，其余设置项总是可以。
    pub(crate) fn setting_editable(&self, row: Setting) -> bool {
        match row {
            Setting::PluginValue(..) => self.plugin_value_editable(row),
            Setting::GithubToken => self.github_token_state() != SecretState::Unavailable,
            _ => true,
        }
    }

    /// 在凭据线程中查找是否已保存 GitHub 令牌，已经查到时使用缓存。
    pub(in crate::app) fn look_up_github_token(&mut self) {
        if self.plugin_runtime.secrets.start_github_lookup() {
            self.query_github_token();
        }
    }

    /// 在凭据线程中查找是否已保存 GitHub 令牌。
    pub(in crate::app) fn query_github_token(&mut self) {
        self.credential_task(|| {
            let available = credentials::available();
            let stored = available && credentials::find_github_token().is_some();
            SecretsDone::github(available, stored, false)
        });
    }

    /// 提交「GitHub 令牌」的输入：留空表示不修改，否则在凭据线程中保存，输入的内容整体替换已
    /// 保存的值。
    pub(in crate::app) fn commit_github_token(&mut self) {
        let Some((_, field)) = self.settings.editing.as_ref() else {
            return;
        };
        let text = field.text().trim().to_owned();
        if text.is_empty() {
            self.settings_cancel_field();
            self.request_redraw();
            return;
        }
        if Token::new(&text).is_none() {
            let message = t!("settings-plugin-github-token-invalid").to_owned();
            self.settings.error = Some((Setting::GithubToken, message));
            self.request_redraw();
            return;
        }
        self.settings_cancel_field();
        self.plugin_runtime.secrets.mark_github(true);
        self.credential_task(move || {
            let saved = credentials::save_github_token(&text);
            forget_cached();
            note_secret_change();
            let stored = saved || credentials::find_github_token().is_some();
            SecretsDone::github(credentials::available(), stored, !saved)
        });
        self.github_token_changed();
    }

    /// 在凭据线程中删除已保存的 GitHub 令牌。
    pub(in crate::app) fn clear_github_token(&mut self) {
        self.settings_cancel_field();
        self.plugin_runtime.secrets.mark_github(false);
        self.credential_task(|| {
            credentials::forget_github_token();
            forget_cached();
            note_secret_change();
            SecretsDone::github(credentials::available(), false, false)
        });
        self.github_token_changed();
    }

    /// 凭据线程送回 GitHub 令牌的读写结果之后：写入失败时提示，并更新界面。
    pub(in crate::app) fn github_token_done(&mut self, failed: bool) {
        if failed {
            let title = t!("settings-plugin-github-token");
            let message = t!("settings-plugin-secret-save-failed", title = title);
            self.notify(NoticeKind::Error, message);
        }
        self.github_token_changed();
    }

    /// 令牌是否已保存的状态变化后，更新「清除」链接和界面。
    fn github_token_changed(&mut self) {
        if self.settings.open {
            let set = self.github_token_state() == SecretState::Set;
            let changed = &mut self.settings.changed;
            changed.retain(|&setting| setting != Setting::GithubToken);
            if set {
                changed.push(Setting::GithubToken);
            }
            self.settings.cache = None;
            self.settings.scroll_base = None;
        }
        self.request_redraw();
    }
}
