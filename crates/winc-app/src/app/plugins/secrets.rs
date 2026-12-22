//! 插件的机密设置：值只保存在系统凭据存储中，由后台的凭据线程按提交顺序读写。
//!
//! 界面只使用「是否已保存」的缓存，不在绘制路径或界面线程上访问凭据存储。命令运行前在凭据线程中
//! 读取所需的值并填入环境变量，后台命令的失败通知和诊断在显示前遮盖本次用到的机密值。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};

use winc_config::plugin::{self, Reference};

use super::background::BackgroundCommand;
use super::*;
use crate::app::terminal::run::RunEntry;
use crate::credentials;

/// 代替机密值显示的固定圆点，长度与值无关。
pub(crate) const DOTS: &str = "••••••••";

/// 机密设置在界面上的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecretState {
    /// 尚未查到是否已保存。
    Unknown,
    /// 已保存。
    Set,
    /// 没有保存。
    Unset,
    /// 系统凭据存储不可用。
    Unavailable,
}

/// 各窗口写入或删除机密设置与 GitHub 令牌的次数，在凭据线程中写入或删除之后加一。
static REVISION: AtomicU64 = AtomicU64::new(0);

/// 记下一次机密设置或 GitHub 令牌的写入或删除。在凭据线程中写入或删除之后调用。
pub(super) fn note_secret_change() {
    REVISION.fetch_add(1, Ordering::AcqRel);
}

/// 各插件的机密设置是否已保存的缓存，在本窗口的读写完成后改变。其他窗口改过之后，本窗口获得
/// 焦点时重新查找（见 [`App::refresh_plugin_secrets`]）。
#[derive(Debug, Default)]
pub(crate) struct SecretCache {
    /// 上次与其他窗口同步时的 [`REVISION`]。
    revision: u64,
    /// 系统凭据存储是否可用，尚未检查时为 `None`。
    available: Option<bool>,
    /// 已查找过的插件及其已保存的机密设置标识。
    stored: BTreeMap<String, BTreeSet<String>>,
    /// 正在查找的插件。
    pending: BTreeSet<String>,
    /// 是否已保存 GitHub 令牌，尚未查到时为 `None`。
    github: Option<bool>,
    /// 是否正在查找 GitHub 令牌。
    github_pending: bool,
}

impl SecretCache {
    /// 返回插件 `plugin` 的机密设置 `key` 的状态。
    pub(crate) fn state(&self, plugin: &str, key: &str) -> SecretState {
        if self.available == Some(false) {
            return SecretState::Unavailable;
        }
        match self.stored.get(plugin) {
            None => SecretState::Unknown,
            Some(keys) if keys.contains(key) => SecretState::Set,
            Some(_) => SecretState::Unset,
        }
    }

    /// 返回 GitHub 令牌在界面上的状态。
    pub(crate) fn github_state(&self) -> SecretState {
        match (self.available, self.github) {
            (Some(false), _) => SecretState::Unavailable,
            (_, None) => SecretState::Unknown,
            (_, Some(true)) => SecretState::Set,
            (_, Some(false)) => SecretState::Unset,
        }
    }

    /// 开始查找 GitHub 令牌是否已保存，返回是否需要查找：已经查到或正在查找时不需要。凭据存储
    /// 不可用时每次都重新检查。
    pub(super) fn start_github_lookup(&mut self) -> bool {
        let known = self.github.is_some() && self.available != Some(false);
        if known || self.github_pending {
            return false;
        }
        self.github_pending = true;
        true
    }

    /// 已经查到 GitHub 令牌是否已保存时开始重新查找，返回是否需要查找：尚未查过或正在查找时
    /// 不需要。
    fn restart_github_lookup(&mut self) -> bool {
        if self.github.is_none() || self.github_pending {
            return false;
        }
        self.github_pending = true;
        true
    }

    /// 记下 GitHub 令牌是否已保存。
    pub(super) fn mark_github(&mut self, stored: bool) {
        self.github = Some(stored);
    }

    /// 系统凭据存储是否已知不可用。
    pub(crate) fn unavailable(&self) -> bool {
        self.available == Some(false)
    }

    /// 记下插件 `plugin` 的机密设置 `key` 是否已保存。尚未查找过的插件不记录，留给查找结果。
    fn mark(&mut self, plugin: &str, key: &str, set: bool) {
        if let Some(keys) = self.stored.get_mut(plugin) {
            if set {
                keys.insert(key.to_owned());
            } else {
                keys.remove(key);
            }
        }
    }
}

/// 凭据线程送回界面线程的结果。不含任何机密值，运行请求除外（见 [`SecretRun`]）。
pub(crate) struct SecretsDone(Done);

enum Done {
    /// 查找了插件已保存的机密设置。
    Listed {
        plugin: String,
        available: bool,
        keys: BTreeSet<String>,
    },
    /// 写入或删除了机密设置：各标识此后是否已保存，以及写入失败的设置标题。
    Changed {
        plugin: String,
        keys: Vec<(String, bool)>,
        failed: Option<String>,
    },
    /// 已读取命令所需的机密设置并填入环境变量。
    Run(Box<SecretRun>),
    /// 查找、写入或删除了 GitHub 令牌：凭据存储是否可用、此后是否已保存、写入是否失败。
    Github {
        available: bool,
        stored: bool,
        failed: bool,
    },
}

impl SecretsDone {
    /// GitHub 令牌的读写结果，见 [`Done::Github`]。
    pub(super) fn github(available: bool, stored: bool, failed: bool) -> Self {
        Self(Done::Github {
            available,
            stored,
            failed,
        })
    }
}

impl std::fmt::Debug for SecretsDone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.0 {
            Done::Listed { .. } => "Listed",
            Done::Changed { .. } => "Changed",
            Done::Run(_) => "Run",
            Done::Github { .. } => "Github",
        };
        f.debug_tuple("SecretsDone").field(&kind).finish()
    }
}

/// 等待读取机密设置的一次命令运行。
pub(in crate::app) struct SecretRun {
    entry: RunEntry,
    background: Option<BackgroundCommand>,
    plugin: String,
    keys: Vec<String>,
}

impl SecretRun {
    /// 读取各机密设置，替换环境变量中的占位文字，读到的值加入后台命令的遮盖列表。
    ///
    /// 没有保存或凭据存储不可用时代入空文字。访问系统的凭据存储：在凭据线程中调用。
    fn read(&mut self) {
        let values: Vec<(String, String)> = (self.keys.iter())
            .map(|key| {
                let value = credentials::find_plugin_secret(&self.plugin, key);
                (marker(key), value.unwrap_or_default())
            })
            .collect();
        for (_, value) in &mut self.entry.config.env {
            for (marker, secret) in &values {
                if value.contains(marker.as_str()) {
                    *value = value.replace(marker.as_str(), secret);
                }
            }
        }
        if let Some(background) = &mut self.background {
            let read = values.into_iter().map(|(_, secret)| secret);
            background
                .mask
                .extend(read.filter(|secret| !secret.is_empty()));
        }
    }
}

/// 机密设置 `key` 在环境变量中的占位文字。设置标识和其他变量的值都不含 NUL，不会与之混淆。
pub(in crate::app) fn marker(key: &str) -> String {
    format!("\0secret:{key}\0")
}

/// 插件 `manifest` 声明了机密设置时返回其标识。
pub(in crate::app) fn secret_owner(manifest: &plugin::Plugin) -> Option<String> {
    (manifest.settings.iter().any(plugin::Setting::is_secret)).then(|| manifest.id.clone())
}

/// 返回命令 `env` 的值中引用的机密设置标识，按首次出现的顺序排列。
pub(in crate::app) fn env_secret_settings(command: &PluginCommand) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for (_, value) in &command.command.run.env {
        for (_, reference) in plugin::references(value) {
            if let Some(Reference::Setting(key)) = reference
                && command.secret_settings.contains(key)
                && !keys.iter().any(|known| known == key)
            {
                keys.push(key.to_owned());
            }
        }
    }
    keys
}

/// 返回命令中引用了机密设置或机密输入的环境变量名。这些变量的值不写进任何进程的命令行。
pub(in crate::app) fn secret_env(command: &PluginCommand) -> Vec<&str> {
    let secret = |reference: Reference<'_>| match reference {
        Reference::Setting(key) => command.secret_settings.contains(key),
        Reference::Input(key) => (command.inputs.iter()).any(|i| i.key == key && i.is_secret()),
        _ => false,
    };
    (command.command.run.env.iter())
        .filter(|(_, value)| plugin::references(value).any(|(_, r)| r.is_some_and(secret)))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// 返回本次运行中机密输入的值，用于遮盖输出。
pub(in crate::app) fn input_secrets(
    command: &PluginCommand,
    inputs: &BTreeMap<String, ResolvedInput>,
) -> Vec<String> {
    (command.inputs.iter())
        .filter(|input| input.is_secret())
        .filter_map(|input| inputs.get(&input.key))
        .map(|item| item.substituted.clone())
        .filter(|value| !value.is_empty())
        .collect()
}

/// 后台命令失败时附带的标准错误输出末尾的最大字节数。
const TAIL: usize = 4096;

/// 把 `text` 中每一处机密值换成 [`DOTS`]。
///
/// 较长的值先替换，避免一个值是另一个值的一部分时留下较长值的其余部分。`tail` 为真时 `text`
/// 是失败原因加上输出的末尾。输出末尾长到可能被截断时，开头可能是机密值的后半段，这一段同样
/// 遮盖。截断处落在字符中间时开头是替换字符，跳过后再比较。
pub(in crate::app) fn mask(text: &mut String, secrets: &[String], tail: bool) {
    let mut secrets: Vec<&str> = (secrets.iter())
        .map(String::as_str)
        .filter(|secret| !secret.is_empty())
        .collect();
    if secrets.is_empty() {
        return;
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    // 失败原因单独占第一行，输出的末尾从第二行开始。
    let start = text.find('\n').map(|at| at + 1);
    let cut = tail && start.is_some_and(|start| text.len() - start + secrets[0].len() >= TAIL);
    for secret in &secrets {
        if text.contains(secret) {
            *text = text.replace(secret, DOTS);
        }
    }
    let Some(start) = start.filter(|_| cut) else {
        return;
    };
    let start = start + text[start..].len() - text[start..].trim_start_matches('\u{FFFD}').len();
    let rest = &text[start..];
    let len = (secrets.iter())
        .flat_map(|secret| secret.char_indices().skip(1).map(|(at, _)| &secret[at..]))
        .filter(|part| rest.starts_with(part))
        .map(str::len)
        .max();
    if let Some(len) = len {
        text.replace_range(start..start + len, DOTS);
    }
}

type Task = Box<dyn FnOnce() + Send>;

/// 凭据线程的任务队列。所有读写按提交顺序执行，先保存再运行的命令一定读到新值。
static QUEUE: Mutex<Option<Sender<Task>>> = Mutex::new(None);

/// 把任务交给凭据线程，线程尚未启动或已退出时先启动。
fn enqueue(task: Task) {
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    let task = match queue.as_ref() {
        Some(sender) => match sender.send(task) {
            Ok(()) => return,
            Err(mpsc::SendError(task)) => task,
        },
        None => task,
    };
    let (sender, receiver) = mpsc::channel::<Task>();
    let spawned = std::thread::Builder::new()
        .name("winc-credentials".into())
        .spawn(move || {
            for task in receiver {
                task();
            }
        });
    // 无法启动线程时改用共用的后台线程执行这一项，不丢弃任务。
    let task = match spawned {
        Ok(_) => match sender.send(task) {
            Ok(()) => {
                *queue = Some(sender);
                return;
            }
            Err(mpsc::SendError(task)) => task,
        },
        Err(_) => task,
    };
    winc_editor::background::spawn_blocking(task);
}

impl App {
    /// 在凭据线程中执行 `work`，结果送回本窗口。没有事件循环（测试）时就地执行。
    pub(super) fn credential_task(&mut self, work: impl FnOnce() -> SecretsDone + Send + 'static) {
        match self.link.proxy.clone() {
            Some(proxy) => enqueue(Box::new(move || {
                let _ = proxy.send_event(UserEvent::PluginSecrets(Box::new(work())));
            })),
            None => {
                let done = work();
                self.receive_plugin_secrets(done);
            }
        }
    }

    /// 返回插件 `plugin` 的机密设置 `key` 的状态。
    pub(crate) fn plugin_secret_state(&self, plugin: &str, key: &str) -> SecretState {
        self.plugin_runtime.secrets.state(plugin, key)
    }

    /// 返回插件 `plugin` 的对话框字段 `field` 为空时显示的提示文字。
    ///
    /// 机密设置按状态显示「未设置」、固定的圆点或凭据存储不可用，清单声明的提示文字优先。
    pub(crate) fn plugin_field_placeholder(
        &self,
        plugin: &str,
        field: &inputs::PluginInputField,
    ) -> String {
        if field.kind != inputs::PluginFieldKind::Setting || !field.spec.is_secret() {
            // 必填的输入在提示中写明「必填」，空着时一眼可见。
            let placeholder = field.spec.placeholder.as_str();
            return match (field.spec.required, placeholder.is_empty()) {
                (false, _) => placeholder.to_owned(),
                (true, true) => t!("settings-plugin-input-required").to_owned(),
                (true, false) => t!(
                    "settings-plugin-input-required-example",
                    placeholder = placeholder
                ),
            };
        }
        match self.plugin_secret_state(plugin, &field.spec.key) {
            SecretState::Unavailable => t!("settings-plugin-secret-unavailable").to_owned(),
            _ if !field.spec.placeholder.is_empty() => field.spec.placeholder.clone(),
            SecretState::Set => DOTS.to_owned(),
            SecretState::Unknown | SecretState::Unset => {
                t!("settings-plugin-secret-not-set").to_owned()
            }
        }
    }

    /// 在后台查找插件 `plugin` 的哪些机密设置已保存，`plugin` 来自 [`secret_owner`]。
    ///
    /// 已查找过的插件使用缓存。凭据存储不可用时每次都重新检查，以便存储恢复后可以使用。
    pub(in crate::app) fn look_up_plugin_secrets(&mut self, plugin: Option<String>) {
        let Some(plugin) = plugin else {
            return;
        };
        let cache = &self.plugin_runtime.secrets;
        if cache.pending.contains(&plugin) || cache.stored.contains_key(&plugin) {
            return;
        }
        self.list_plugin_secrets(plugin);
    }

    /// 在凭据线程中查找插件 `plugin` 的哪些机密设置已保存。
    fn list_plugin_secrets(&mut self, plugin: String) {
        self.plugin_runtime.secrets.pending.insert(plugin.clone());
        self.credential_task(move || {
            let available = credentials::available();
            let keys = if available {
                credentials::plugin_secret_keys(&plugin)
                    .into_iter()
                    .collect()
            } else {
                BTreeSet::new()
            };
            SecretsDone(Done::Listed {
                plugin,
                available,
                keys,
            })
        });
    }

    /// 在后台把 `value` 保存为插件 `plugin` 的机密设置 `key`，`title` 是失败时提示的设置标题。
    pub(in crate::app) fn save_plugin_secret(
        &mut self,
        plugin: &str,
        key: &str,
        title: &str,
        value: String,
    ) {
        self.plugin_runtime.secrets.mark(plugin, key, true);
        let (plugin, key, title) = (plugin.to_owned(), key.to_owned(), title.to_owned());
        self.credential_task(move || {
            let saved = credentials::save_plugin_secret(&plugin, &key, &value);
            note_secret_change();
            let stored = saved || credentials::plugin_secret_keys(&plugin).contains(&key);
            SecretsDone(Done::Changed {
                plugin,
                keys: vec![(key, stored)],
                failed: (!saved).then_some(title),
            })
        });
        self.plugin_secrets_changed();
    }

    /// 在后台删除插件 `plugin` 的机密设置 `keys`。
    pub(in crate::app) fn clear_plugin_secrets(&mut self, plugin: &str, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        for key in &keys {
            self.plugin_runtime.secrets.mark(plugin, key, false);
        }
        let plugin = plugin.to_owned();
        self.credential_task(move || {
            for key in &keys {
                credentials::forget_plugin_secret(&plugin, key);
            }
            note_secret_change();
            SecretsDone(Done::Changed {
                plugin,
                keys: keys.into_iter().map(|key| (key, false)).collect(),
                failed: None,
            })
        });
        self.plugin_secrets_changed();
    }

    /// 插件 `plugin` 已被移除或换了来源：在后台删除它保存的全部机密设置，包括清单中已不再声明的。
    pub(in crate::app) fn forget_all_plugin_secrets(&mut self, plugin: &str) {
        self.plugin_runtime.secrets.stored.remove(plugin);
        let plugin = plugin.to_owned();
        self.credential_task(move || {
            credentials::forget_plugin_secrets(&plugin);
            note_secret_change();
            SecretsDone(Done::Changed {
                plugin,
                keys: Vec::new(),
                failed: None,
            })
        });
    }

    /// 其他窗口写入或删除过机密设置或 GitHub 令牌时，重新查找本窗口查过的插件和令牌。查到之前
    /// 仍显示原来的状态。窗口获得焦点时调用。
    pub(in crate::app) fn refresh_plugin_secrets(&mut self) {
        let revision = REVISION.load(Ordering::Acquire);
        let cache = &mut self.plugin_runtime.secrets;
        if cache.revision == revision {
            return;
        }
        cache.revision = revision;
        let plugins: BTreeSet<String> = (cache.stored.keys())
            .chain(&cache.pending)
            .cloned()
            .collect();
        for plugin in plugins {
            self.list_plugin_secrets(plugin);
        }
        if self.plugin_runtime.secrets.restart_github_lookup() {
            self.query_github_token();
        }
    }

    /// 在凭据线程中读取命令所需的机密设置，读完后启动命令。
    pub(in crate::app) fn run_with_plugin_secrets(
        &mut self,
        entry: RunEntry,
        background: Option<BackgroundCommand>,
        keys: Vec<String>,
    ) -> bool {
        let Some(plugin) = entry
            .plugin
            .as_ref()
            .map(|command| command.plugin_id.clone())
        else {
            return false;
        };
        let mut run = Box::new(SecretRun {
            entry,
            background,
            plugin,
            keys,
        });
        self.credential_task(move || {
            run.read();
            SecretsDone(Done::Run(run))
        });
        true
    }

    /// 处理凭据线程送回的结果。
    pub(in crate::app) fn receive_plugin_secrets(&mut self, done: SecretsDone) {
        match done.0 {
            Done::Listed {
                plugin,
                available,
                keys,
            } => {
                let cache = &mut self.plugin_runtime.secrets;
                cache.pending.remove(&plugin);
                cache.available = Some(available);
                if available {
                    cache.stored.insert(plugin, keys);
                } else {
                    cache.stored.remove(&plugin);
                }
                self.plugin_secrets_changed();
            }
            Done::Changed {
                plugin,
                keys,
                failed,
            } => {
                for (key, set) in &keys {
                    self.plugin_runtime.secrets.mark(&plugin, key, *set);
                }
                if let Some(title) = failed {
                    let message = t!("settings-plugin-secret-save-failed", title = title.as_str());
                    self.notify(NoticeKind::Error, message);
                }
                if !keys.is_empty() {
                    self.plugin_secrets_changed();
                }
            }
            Done::Run(run) => {
                let SecretRun {
                    entry, background, ..
                } = *run;
                self.dispatch_plugin_run(entry, background);
            }
            Done::Github {
                available,
                stored,
                failed,
            } => {
                let cache = &mut self.plugin_runtime.secrets;
                cache.github_pending = false;
                cache.available = Some(available);
                cache.github = available.then_some(stored);
                self.github_token_done(failed);
            }
        }
    }

    /// 是否已保存的状态变化后，更新设置页的恢复链接、对话框中的机密设置和界面。
    pub(in crate::app) fn plugin_secrets_changed(&mut self) {
        let unavailable = self.plugin_runtime.secrets.unavailable();
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            for field in &mut dialog.fields {
                if field.kind == inputs::PluginFieldKind::Setting && field.spec.is_secret() {
                    field.disabled = unavailable;
                }
            }
        }
        if self.settings.open {
            self.refresh_plugin_details();
            self.refresh_plugin_reset_links();
            self.settings.cache = None;
            self.settings.scroll_base = None;
        }
        self.request_redraw();
    }
}
