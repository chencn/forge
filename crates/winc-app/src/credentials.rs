//! Git 的 HTTP(S) 凭据、私钥口令和远程连接的 SSH 登录密码的保存位置：操作系统的凭据存储，不写入
//! 文件。
//!
//! macOS 为钥匙串，Windows 为凭据管理器，其他 Unix 平台为 Secret Service（D-Bus）。条目分属
//! 六个服务名（[`GIT`]、[`KEY`]、[`SSH`]、[`PLUGIN`]、[`GITHUB`]、[`AI`]）。Git 条目的名称是
//! `协议://主机` 或 `协议://用户名@主机`，SSH 条目的名称是连接目标，两者的内容都是用户名、换行符
//! 和密码。私钥口令条目的名称是密钥文件的路径，内容是文件摘要、换行符和口令。插件机密设置的条目
//! 名称是 `插件标识/设置标识`，内容是设置值本身。GitHub 令牌和模型服务的密钥各只有一个条目，内容
//! 是令牌或密钥本身。测试中使用进程内的表，不访问系统的凭据存储。

use std::borrow::Cow;

use sha2::{Digest, Sha256};

#[cfg(all(target_os = "macos", not(test)))]
#[path = "credentials/macos.rs"]
mod imp;
#[cfg(all(windows, not(test)))]
#[path = "credentials/windows.rs"]
mod imp;
#[cfg(all(unix, not(target_os = "macos"), not(test)))]
#[path = "credentials/secret_service.rs"]
mod imp;
#[cfg(any(test, not(any(unix, windows))))]
mod imp {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    /// 各条目，键是（服务名，条目名）。
    static ENTRIES: Mutex<BTreeMap<(String, String), String>> = Mutex::new(BTreeMap::new());

    fn entries() -> std::sync::MutexGuard<'static, BTreeMap<(String, String), String>> {
        ENTRIES.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn key(service: &str, name: &str) -> (String, String) {
        (service.to_owned(), name.to_owned())
    }

    pub(super) fn available() -> bool {
        cfg!(test)
    }

    pub(super) fn get(service: &str, name: &str) -> Option<String> {
        available().then(|| entries().get(&key(service, name)).cloned())?
    }

    pub(super) fn set(service: &str, name: &str, secret: &str) -> bool {
        available() && {
            entries().insert(key(service, name), secret.to_owned());
            true
        }
    }

    pub(super) fn delete(service: &str, name: &str) {
        if available() {
            entries().remove(&key(service, name));
        }
    }

    pub(super) fn names(service: &str) -> Vec<String> {
        if !available() {
            return Vec::new();
        }
        let entries = entries();
        let found = entries.keys().filter(|(owner, _)| owner == service);
        found.map(|(_, name)| name.clone()).collect()
    }
}

/// Git 的 HTTP(S) 凭据在系统凭据存储中所属的服务名，用户在系统的钥匙串工具中按此名称查找。
const GIT: &str = "Winc Git";
/// Git 操作用到的私钥口令所属的服务名。
const KEY: &str = "Winc SSH Key";
/// 远程连接的 SSH 登录密码所属的服务名，与 [`GIT`] 分开：关闭其中一类时只清除这一类。
const SSH: &str = "Winc SSH";
/// 插件机密设置所属的服务名，与其他服务名分开。
const PLUGIN: &str = "Winc Plugin";
/// 社区插件列表访问 GitHub 接口所用令牌的服务名，与插件机密设置分开，插件读不到。
const GITHUB: &str = "Winc GitHub";
/// GitHub 令牌的条目名。
const GITHUB_ENTRY: &str = "token";
/// 模型服务的密钥的服务名，与插件机密设置分开，插件读不到。
const AI: &str = "Winc AI";
/// 模型服务的密钥的条目名。
const AI_ENTRY: &str = "api-key";

/// 一份已保存的凭据。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Credential {
    /// 用户名。
    pub username: String,
    /// 密码或访问令牌。
    pub password: String,
}

/// 是否有可用的系统凭据存储。
pub(crate) fn available() -> bool {
    imp::available()
}

/// 返回 `scheme://host` 的条目名；`username` 不为空时是该用户名专用的条目。
fn entry(origin: &str, username: Option<&str>) -> Option<String> {
    let (scheme, host) = origin.split_once("://")?;
    Some(match username {
        Some(user) => format!("{scheme}://{user}@{host}"),
        None => origin.to_owned(),
    })
}

/// 读取服务 `service` 的条目 `name`。
fn read(service: &str, name: &str) -> Option<Credential> {
    let secret = imp::get(service, name)?;
    let (username, password) = secret.split_once('\n')?;
    Some(Credential {
        username: username.to_owned(),
        password: password.to_owned(),
    })
}

/// 返回为 `origin`（`scheme://host`）保存的凭据；`username` 不为空时只返回该用户名的凭据。
pub(crate) fn find(origin: &str, username: Option<&str>) -> Option<Credential> {
    let found = read(GIT, &entry(origin, username)?)?;
    username
        .is_none_or(|user| user == found.username)
        .then_some(found)
}

/// 保存 `origin` 的凭据，返回是否成功。
///
/// 写入两个条目：该用户名专用的条目，以及地址不含用户名时使用的条目。第一个写入失败时不写第二个，
/// 用户取消系统的对话框后不再次显示。
pub(crate) fn save(origin: &str, credential: &Credential) -> bool {
    // 用户名含换行符时无法按「用户名、换行符、密码」存取。
    if credential.username.contains('\n') {
        return false;
    }
    let (Some(own), Some(shared)) = (
        entry(origin, Some(&credential.username)),
        entry(origin, None),
    ) else {
        return false;
    };
    let secret = format!("{}\n{}", credential.username, credential.password);
    imp::set(GIT, &own, &secret) && imp::set(GIT, &shared, &secret)
}

/// 删除 `origin` 的凭据；`username` 不为空时只删除该用户名的凭据。
pub(crate) fn forget(origin: &str, username: Option<&str>) {
    let Some(shared) = entry(origin, None) else {
        return;
    };
    if let Some(user) = username {
        if let Some(name) = entry(origin, Some(user)) {
            imp::delete(GIT, &name);
        }
        if read(GIT, &shared).is_some_and(|found| found.username != user) {
            return;
        }
    }
    imp::delete(GIT, &shared);
}

/// 删除全部已保存的 Git 凭据和私钥口令，返回涉及的地址与密钥数（个）。
pub(crate) fn forget_all() -> usize {
    let names = imp::names(GIT);
    for name in &names {
        imp::delete(GIT, name);
    }
    let keys = imp::names(KEY);
    for name in &keys {
        imp::delete(KEY, name);
    }
    hosts(&names) + keys.len()
}

/// 返回为私钥文件 `key` 保存的口令。保存后文件内容变了（改了口令或换了密钥）时删除条目并返回
/// `None`。访问系统的凭据存储，应在后台线程调用（见 [`find_ssh`]）。
pub(crate) fn find_passphrase(key: &str) -> Option<String> {
    let saved = imp::get(KEY, key)?;
    match saved.split_once('\n') {
        Some((digest, passphrase)) if digest == key_digest(key) => Some(passphrase.to_owned()),
        _ => {
            imp::delete(KEY, key);
            None
        }
    }
}

/// 保存私钥文件 `key` 的口令和文件摘要，返回是否成功。应在后台线程调用。
pub(crate) fn save_passphrase(key: &str, passphrase: &str) -> bool {
    imp::set(KEY, key, &format!("{}\n{passphrase}", key_digest(key)))
}

/// 返回私钥文件内容的 SHA-256（小写十六进制）。
///
/// 读不到文件时返回空串，条目只按路径匹配：`ssh` 的提示会截断超过 100 字节的路径。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：本机 `ssh` 使用的私钥文件"
)]
fn key_digest(key: &str) -> String {
    let Ok(bytes) = std::fs::read(&*key_path(key)) else {
        return String::new();
    };
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 把 `ssh` 提示中的路径换成本系统可打开的写法：Windows 上 Git 附带的 `ssh` 把 `C:/` 写作
/// `/c/`。
fn key_path(key: &str) -> Cow<'_, str> {
    if cfg!(windows)
        && let [b'/', drive, b'/', ..] = key.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        return Cow::Owned(format!("{}:{}", char::from(*drive), &key[2..]));
    }
    Cow::Borrowed(key)
}

/// 删除私钥文件 `key` 的口令。应在后台线程调用。
pub(crate) fn forget_passphrase(key: &str) {
    imp::delete(KEY, key);
}

/// 返回为连接目标 `target` 保存的 SSH 登录密码；`username` 是保存时 `ssh` 提示中的
/// `用户@主机`，由调用方核对它与这次的提示相同。
///
/// 访问系统的凭据存储，可能等待用户解锁钥匙串：应在后台线程调用。
pub(crate) fn find_ssh(target: &str) -> Option<Credential> {
    read(SSH, target)
}

/// 保存连接目标 `target` 的 SSH 登录密码，返回是否成功；`login` 是 `ssh` 提示中的
/// `用户@主机`，含换行符时不保存。应在后台线程调用（见 [`find_ssh`]）。
pub(crate) fn save_ssh(target: &str, login: &str, password: &str) -> bool {
    !login.contains('\n') && imp::set(SSH, target, &format!("{login}\n{password}"))
}

/// 删除连接目标 `target` 的 SSH 登录密码。应在后台线程调用（见 [`find_ssh`]）。
pub(crate) fn forget_ssh(target: &str) {
    imp::delete(SSH, target);
}

/// 删除全部已保存的 SSH 登录密码，返回删除的条数。应在后台线程调用（见 [`find_ssh`]）。
pub(crate) fn forget_all_ssh() -> usize {
    let names = imp::names(SSH);
    for name in &names {
        imp::delete(SSH, name);
    }
    names.len()
}

/// 返回插件 `plugin` 的机密设置 `key` 的条目名。
fn plugin_entry(plugin: &str, key: &str) -> String {
    format!("{plugin}/{key}")
}

/// 返回插件 `plugin` 的机密设置 `key` 保存的值，没有保存或无法读取时返回 `None`。
///
/// 访问系统的凭据存储，可能等待用户解锁钥匙串：应在后台线程调用。
pub(crate) fn find_plugin_secret(plugin: &str, key: &str) -> Option<String> {
    imp::get(PLUGIN, &plugin_entry(plugin, key))
}

/// 保存插件 `plugin` 的机密设置 `key`，返回是否成功。应在后台线程调用。
pub(crate) fn save_plugin_secret(plugin: &str, key: &str, secret: &str) -> bool {
    imp::set(PLUGIN, &plugin_entry(plugin, key), secret)
}

/// 删除插件 `plugin` 的机密设置 `key`。应在后台线程调用。
pub(crate) fn forget_plugin_secret(plugin: &str, key: &str) {
    imp::delete(PLUGIN, &plugin_entry(plugin, key));
}

/// 返回插件 `plugin` 已保存的机密设置的标识。只读取条目名，不读取内容。应在后台线程调用。
pub(crate) fn plugin_secret_keys(plugin: &str) -> Vec<String> {
    let prefix = format!("{plugin}/");
    let names = imp::names(PLUGIN);
    names
        .iter()
        .filter_map(|name| name.strip_prefix(&prefix))
        .map(str::to_owned)
        .collect()
}

/// 删除插件 `plugin` 的全部机密设置，返回删除的条数。应在后台线程调用。
pub(crate) fn forget_plugin_secrets(plugin: &str) -> usize {
    let keys = plugin_secret_keys(plugin);
    for key in &keys {
        forget_plugin_secret(plugin, key);
    }
    keys.len()
}

/// 应用自身保存在系统凭据存储中的密钥，每项只有一个条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppSecret {
    /// 读取 GitHub 仓库说明所用的令牌。
    GithubToken,
    /// 模型服务的密钥。
    AiApiKey,
}

impl AppSecret {
    /// 全部密钥，顺序与枚举值相同。
    pub(crate) const ALL: [AppSecret; 2] = [AppSecret::GithubToken, AppSecret::AiApiKey];

    /// 条目的服务名和条目名。
    fn entry(self) -> (&'static str, &'static str) {
        match self {
            AppSecret::GithubToken => (GITHUB, GITHUB_ENTRY),
            AppSecret::AiApiKey => (AI, AI_ENTRY),
        }
    }
}

/// 返回已保存的密钥 `secret`，没有保存或无法读取时返回 `None`。
///
/// 访问系统的凭据存储，可能等待用户解锁钥匙串：应在后台线程调用。
pub(crate) fn find_app_secret(secret: AppSecret) -> Option<String> {
    let (service, name) = secret.entry();
    imp::get(service, name)
}

/// 是否已保存密钥 `secret`。只读取条目名，不读取内容。应在后台线程调用。
pub(crate) fn has_app_secret(secret: AppSecret) -> bool {
    let (service, name) = secret.entry();
    imp::names(service).iter().any(|saved| saved == name)
}

/// 把密钥 `secret` 保存为 `value`，返回是否成功。应在后台线程调用。
pub(crate) fn save_app_secret(secret: AppSecret, value: &str) -> bool {
    let (service, name) = secret.entry();
    imp::set(service, name, value)
}

/// 删除已保存的密钥 `secret`。应在后台线程调用。
pub(crate) fn forget_app_secret(secret: AppSecret) {
    let (service, name) = secret.entry();
    imp::delete(service, name);
}

/// 返回条目 `names` 涉及的地址数：同一地址的两个条目只计一次。
fn hosts(names: &[String]) -> usize {
    let mut hosts: Vec<&str> = names
        .iter()
        .map(|name| {
            name.rsplit_once('@')
                .map_or(name.as_str(), |(_, host)| host)
        })
        .map(|name| name.rsplit_once("://").map_or(name, |(_, host)| host))
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    hosts.len()
}

#[cfg(test)]
mod tests;
