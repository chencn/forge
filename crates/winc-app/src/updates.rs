//! 应用内更新（macOS 以外的平台）：以 AppImage 运行时（`appimage`）、由安装包安装时
//! （`installer`）检查新版本，下载核对后安装。其他安装方式（deb、rpm、Arch 包、Windows 便携版）
//! 同样检查，找到新版本时只提醒，由下载页或包管理器取得（[`Delivery`]）。
//!
//! 更新通道和 EdDSA 公钥在构建时由 `WINC_UPDATE_CHANNELS`、`WINC_UPDATE_PUBLIC_KEY` 给出，两者
//! 都有才启用；应用在启动后 [`FIRST_CHECK`]、之后每隔 [`CHECK_INTERVAL`] 检查一次。用户选择
//! 状态栏的提示后才下载（[`install`]），核对长度和签名后提示重新启动（[`restart`]）。

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use blake2::{Blake2b512, Digest as _};
use ed25519_dalek::{Signature, VerifyingKey};
use winc_i18n::t;

use crate::web::{Failure, curl, fetch, wget};
use crate::winc::UpdateState;
#[cfg(unix)]
use appimage as platform;
#[cfg(windows)]
use installer as platform;
pub use platform::FEED_FILE;

/// 启动后第一次检查前的等待时间。
///
/// 该时长覆盖打开窗口与恢复标签的耗时，避免检查与启动阶段争用网络和线程。
const FIRST_CHECK: Duration = Duration::from_secs(5);
/// 两次检查之间的间隔：86 400 秒，即 24 小时。
///
/// 该值决定了更新提示的最长延迟；按天更新即可满足发布节奏。
const CHECK_INTERVAL: Duration = Duration::from_secs(86_400);
/// 等待下一次检查期间查看系统时间的间隔（10 分钟）。
///
/// 该值决定电脑从睡眠中恢复后最迟多久补上到期的检查；每次只读一次时钟。
const CHECK_POLL: Duration = Duration::from_secs(600);
/// 请求一个通道的 appcast 的等待上限（秒）。
///
/// 超过该时长仍未返回时，该通道按没有回应处理。
const FEED_TIMEOUT: u64 = 15;
/// 下载时读取已下载大小的间隔。
///
/// 取 200 毫秒：进度每秒更新五次，看起来是连续的，读取文件大小的开销可以忽略。
const PROGRESS_POLL: Duration = Duration::from_millis(200);
/// 下载更新包的等待上限（秒）。
///
/// 超过该时长仍未返回时按下载失败处理；该时长按慢速网络下传输完整个安装包留出余量。
const DOWNLOAD_TIMEOUT: u64 = 1800;
/// appcast 中 Sparkle 扩展元素的 XML 命名空间。
///
/// appcast 格式来自 Sparkle，各更新项用该命名空间下的元素和属性描述。
const SPARKLE: &str = "http://www.andymatuschak.org/xml-namespaces/sparkle";

/// Forge 原版更新清单（Tauri latest.json），与 Forge 1.x 使用同一地址和同一把公钥。
#[cfg(windows)]
const FORGE_LATEST_URL: &str =
    "https://github.com/chencn/forge/releases/latest/download/latest.json";
/// Forge 原版 `tauri.conf.json` 中 `plugins.updater.pubkey` 钉死的更新公钥（minisign 公钥文件
/// 的 base64）。验签只认这一把，和原版 Forge 更新包完全兼容。
#[cfg(windows)]
const FORGE_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE0MDhGMzE3NThBMjAwQTAKUldTZ0FLSllGL01JcFBJclhCWHVkODVXWVpRa05MSjY2bm1RZEhyelppUkVuaU5nVTh2TUVWdlkK";
/// Forge 原版公钥里的 minisign key id（`A408F31758A200A0`）。
#[cfg(windows)]
const FORGE_KEY_ID: [u8; 8] = [0xA0, 0x00, 0xA2, 0x58, 0x17, 0xF3, 0x08, 0xA4];
/// GitHub 直连超时后用的镜像前缀；与 Forge 原版默认的更新镜像一致。签名在本地校验，镜像只
/// 负责搬运字节。
#[cfg(windows)]
const FORGE_MIRRORS: [&str; 2] = ["https://gh-proxy.com/", "https://gh-proxy.org/"];

/// appcast 中的一个更新包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// 版本号，如 `0.1.369`。
    pub version: String,
    /// 下载地址。
    pub url: String,
    /// 文件大小（字节）；Forge 的 latest.json 不提供大小时为 0。
    pub length: u64,
    /// 整个文件的 Ed25519 签名（Winc appcast）。
    pub signature: [u8; 64],
    /// Forge latest.json 的 Tauri minisign 签名文件内容（base64）；原版 Forge 更新包用它验签。
    pub tauri_signature: Option<String>,
}

/// 应用交给更新器的回调，可在任意线程调用。
struct Hooks {
    /// 通知应用找到的新版本号；没有新版本时为 `None`，应用据此撤下提示。
    found: Box<dyn Fn(Option<String>) + Send + Sync>,
    /// 通知应用更新状态的变化。
    state: Box<dyn Fn(UpdateState) + Send + Sync>,
}

/// 找到新版本以后怎样取得它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// 由应用下载、核对后安装：AppImage 和 Windows 的安装包。
    Install,
    /// 由 pacman 从 Winc 的软件源更新：Arch 包。
    Pacman,
    /// 由 Scoop 更新：Scoop 装的 Windows 便携版。
    Scoop,
    /// 只提醒，从下载页取得：deb、rpm 和 Windows 便携版。
    Download,
}

/// 启用后的更新器。
struct Updater {
    /// 各通道 appcast 的完整下载地址。
    feeds: Vec<String>,
    /// 核对签名用的公钥。
    key: VerifyingKey,
    /// 由应用自己更新的安装路径：AppImage 文件，或安装包安装的 `winc.exe`；其他安装方式为
    /// `None`，只提醒。
    target: Option<PathBuf>,
    /// 找到新版本以后怎样取得它。
    delivery: Delivery,
    hooks: Hooks,
}

/// 更新器进行中的任务与已找到的更新包。
#[derive(Default)]
struct Work {
    /// 是否有检查或下载正在进行；同一时间只进行一项任务。
    busy: bool,
    /// 上次检查找到的更新包。
    item: Option<Item>,
    /// 已核对签名、等待进程退出后运行的程序：替换完成的 AppImage 或下载完成的安装包。
    ready: Option<PathBuf>,
}

static UPDATER: OnceLock<Updater> = OnceLock::new();
static WORK: Mutex<Work> = Mutex::new(Work {
    busy: false,
    item: None,
    ready: None,
});
/// 进程退出后是否启动新版本：由 [`restart`] 置位，由 [`cancel_restart`] 清除。
static RELAUNCH: AtomicBool = AtomicBool::new(false);

/// 外部安装器已经接手这次升级：进程退出后不再运行应用内已准备好的更新。
static INSTALLER_HANDLES_UPDATE: AtomicBool = AtomicBool::new(false);

/// 返回是否启用了更新检查。
///
/// 构建时同时给出了更新通道和公钥时启用；当前安装不由应用自己更新时只提醒（[`Delivery`]）。
///
/// `tick` 在启动后 [`FIRST_CHECK`]、之后每隔 [`CHECK_INTERVAL`] 在后台线程上调用。
/// 是否调用 [`check`] 由应用按设置决定。
pub fn start(
    found: impl Fn(Option<String>) + Send + Sync + 'static,
    state: impl Fn(UpdateState) + Send + Sync + 'static,
    tick: impl Fn() + Send + 'static,
) -> bool {
    #[cfg(windows)]
    let (feeds, key) = (
        vec![FORGE_LATEST_URL.to_owned()],
        forge_public_key().map(|(key, _)| key),
    );
    #[cfg(not(windows))]
    let (feeds, key) = (
        feeds(option_env!("WINC_UPDATE_CHANNELS").unwrap_or_default()),
        option_env!("WINC_UPDATE_PUBLIC_KEY").and_then(public_key),
    );
    let Some(key) = key else {
        return false;
    };
    if feeds.is_empty() {
        return false;
    }
    let target = platform::locate();
    let delivery = match &target {
        Some(_) => Delivery::Install,
        None if from_pacman() => Delivery::Pacman,
        None if cfg!(windows) && std::env::current_exe().is_ok_and(|exe| from_scoop(&exe)) => {
            Delivery::Scoop
        }
        None => Delivery::Download,
    };
    let hooks = Hooks {
        found: Box::new(found),
        state: Box::new(state),
    };
    let updater = Updater {
        feeds,
        key,
        target,
        delivery,
        hooks,
    };
    if UPDATER.set(updater).is_err() {
        return true;
    }
    report(UpdateState::Idle);
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            tick();
            // 按系统时间计：线程的休眠不计入电脑睡眠的时间，每天合盖的电脑上休眠 24 小时实际
            // 历时数天。
            let checked = std::time::SystemTime::now();
            while checked
                .elapsed()
                .is_ok_and(|passed| passed < CHECK_INTERVAL)
            {
                std::thread::sleep(CHECK_POLL);
            }
        }
    });
    true
}

/// 找到新版本以后怎样取得它；没有启用更新检查时返回 `None`。
pub fn delivery() -> Option<Delivery> {
    UPDATER.get().map(|updater| updater.delivery)
}

/// 是否由 Arch 的 pacman 安装：程序是 `/usr/bin/winc`，pacman 的本地数据库里有 winc 包。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：程序自身和 pacman 的数据库在本机"
)]
fn from_pacman() -> bool {
    cfg!(unix)
        && std::env::current_exe().is_ok_and(|exe| exe == Path::new("/usr/bin/winc"))
        && std::fs::read_dir("/var/lib/pacman/local").is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("winc-"))
        })
}

/// 程序 `exe` 是否由 Scoop 安装：Scoop 在所装程序的目录里留下安装记录，新版叫
/// `scoop-install.json`，旧版叫 `install.json` 和 `manifest.json`。
#[allow(clippy::disallowed_methods, reason = "只访问本机：程序自身所在的目录")]
fn from_scoop(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    let has = |name: &str| dir.join(name).is_file();
    has("scoop-install.json") || (has("install.json") && has("manifest.json"))
}

/// 在后台检查更新。
pub fn check() {
    let Some(updater) = UPDATER.get() else {
        return;
    };
    // 已有核对过的更新在等重新启动：不再检查，否则状态退回「发现新版本」，提示随之消失。
    if work(|w| w.ready.is_some()) || !begin() {
        return;
    }
    report(UpdateState::Checking);
    std::thread::spawn(move || {
        // `Err` 是各通道都失败的原因；`Ok(None)` 表示没有更新的版本。
        #[cfg(windows)]
        let newer = forge_latest(&updater.feeds[0], &updater.key)
            .map(|item| item.filter(|item| newer(&item.version, winc_version::VERSION)));
        #[cfg(not(windows))]
        let newer = race(&updater.feeds, &updater.key).map(|xml| {
            newest(&xml, std::env::consts::ARCH)
                .filter(|item| newer(&item.version, winc_version::VERSION))
        });
        work(|w| {
            w.busy = false;
            if let Ok(found) = &newer {
                w.item.clone_from(found);
            }
        });
        match newer {
            Err(failure) => report(UpdateState::Failed(Some(failure))),
            Ok(None) => {
                (updater.hooks.found)(None);
                report(UpdateState::Latest);
            }
            Ok(Some(item)) => {
                (updater.hooks.found)(Some(item.version.clone()));
                report(UpdateState::Found(item.version));
            }
        }
    });
}

/// 在后台下载上次检查找到的更新包，核对后准备安装。
///
/// 成功后状态为 [`UpdateState::Ready`]。没有找到过更新包、已有检查或下载在进行、当前安装不由
/// 应用自己更新时不执行任何操作。
pub fn install() {
    let Some(updater) = UPDATER.get() else {
        return;
    };
    let Some(target) = &updater.target else {
        return;
    };
    let Some(item) = work(|w| w.item.clone()) else {
        return;
    };
    // 已经准备好的更新不重新下载：退出时运行的是那份核对过的文件。
    if work(|w| w.ready.is_some()) || !begin() {
        return;
    }
    report(UpdateState::Downloading(item.version.clone(), 0));
    std::thread::spawn(move || {
        // 百分比变了才通知应用，每次通知都会重画各个窗口。
        let shown = std::cell::Cell::new(0);
        let progress = |percent: u8| {
            if percent != shown.replace(percent) {
                report(UpdateState::Downloading(item.version.clone(), percent));
            }
        };
        let result = platform::prepare(&item, target, &updater.key, &progress);
        work(|w| {
            w.busy = false;
            if let Ok(program) = &result {
                w.ready = Some(program.clone());
            }
        });
        match result {
            Ok(_) => report(UpdateState::Ready(item.version)),
            Err(e) => {
                eprintln!("winc: 无法安装更新 {}：{e}", item.version);
                report(UpdateState::InstallFailed(e));
            }
        }
    });
}

/// 要求进程退出后启动新版本；调用方随后正常退出。
pub fn restart() {
    RELAUNCH.store(true, Ordering::Relaxed);
}

/// 清除退出后启动新版本的要求。
pub fn cancel_restart() {
    RELAUNCH.store(false, Ordering::Relaxed);
}

/// 外部安装器要求应用退出（`--quit-for-update`）：取消退出后的重启，并丢弃应用内已准备好的
/// 更新，避免旧进程退出后和外部安装器同时运行两个升级。
pub fn cancel_for_installer() {
    INSTALLER_HANDLES_UPDATE.store(true, Ordering::Relaxed);
    RELAUNCH.store(false, Ordering::Relaxed);
    let _ = work(|w| w.ready.take());
}

/// 事件循环结束、进程退出前调用：把准备好的更新交给 `platform::after_exit`。
/// 该函数在要求过重新启动时于本进程结束后启动新版本；返回是否会启动新版本。
pub fn after_exit() -> bool {
    if INSTALLER_HANDLES_UPDATE.load(Ordering::Relaxed) {
        let _ = work(|w| w.ready.take());
        return false;
    }
    let Some(program) = work(|w| w.ready.take()) else {
        return false;
    };
    let relaunch = RELAUNCH.load(Ordering::Relaxed);
    platform::after_exit(&program, relaunch);
    relaunch
}

/// 调用应用注册的回调，通知更新状态的变化。
fn report(state: UpdateState) {
    if let Some(updater) = UPDATER.get() {
        (updater.hooks.state)(state);
    }
}

/// 持有 [`WORK`] 锁执行 `f`；锁中毒时取回内部数据继续执行。
fn work<T>(f: impl FnOnce(&mut Work) -> T) -> T {
    f(&mut WORK.lock().unwrap_or_else(PoisonError::into_inner))
}

/// 标记开始一项任务，返回是否成功开始；已有任务在进行时返回 `false`。
fn begin() -> bool {
    work(|w| !std::mem::replace(&mut w.busy, true))
}

/// 由以空格分隔的 `名字=地址` 通道列表得出各通道 appcast 的完整地址。
fn feeds(channels: &str) -> Vec<String> {
    channels
        .split_whitespace()
        .filter_map(|pair| pair.split_once('=').map(|(_, base)| base))
        .filter(|base| !base.is_empty())
        .map(|base| format!("{}/{FEED_FILE}", base.trim_end_matches('/')))
        .collect()
}

/// 由 base64 编码的 32 字节公钥得出 [`VerifyingKey`]。
fn public_key(base64: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = decode_base64(base64)?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// 解码 Forge 原版 tauri.conf.json 里的 minisign 公钥（整份公钥文件文本的 base64）：返回
/// Ed25519 公钥和 8 字节 key id。
#[cfg(windows)]
fn forge_public_key() -> Option<(VerifyingKey, [u8; 8])> {
    let text = String::from_utf8(decode_base64(FORGE_PUBLIC_KEY)?).ok()?;
    let line = text.lines().nth(1)?.trim();
    let raw = decode_base64(line)?;
    if raw.len() != 42 || raw[..2] != *b"Ed" {
        return None;
    }
    let key_id: [u8; 8] = raw[2..10].try_into().ok()?;
    if key_id != FORGE_KEY_ID {
        return None;
    }
    let key = VerifyingKey::from_bytes(&raw[10..42].try_into().ok()?).ok()?;
    Some((key, key_id))
}

/// 从 Forge 原版 latest.json 取出 Windows x64 NSIS 条目，并给地址套上取回清单时用的镜像前缀。
#[cfg(windows)]
fn forge_item(json: &str, prefix: &str) -> Option<Item> {
    let doc: serde_json::Value = serde_json::from_str(json).ok()?;
    let version = doc.get("version")?.as_str()?.trim();
    if version.is_empty()
        || !version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
    {
        return None;
    }
    let platforms = doc.get("platforms")?;
    let entry = platforms
        .get("windows-x86_64-nsis")
        .or_else(|| platforms.get("windows-x86_64"))?;
    let signature = entry.get("signature")?.as_str()?.trim().to_owned();
    if signature.is_empty() {
        return None;
    }
    let url = entry.get("url")?.as_str()?.trim();
    if !url.starts_with("https://github.com/") {
        return None;
    }
    Some(Item {
        version: version.to_owned(),
        url: format!("{prefix}{url}"),
        length: 0,
        signature: [0; 64],
        tauri_signature: Some(signature),
    })
}

/// 并发请求 Forge 原版 latest.json（直连 + 镜像），返回最先取到的有效清单。
#[cfg(windows)]
fn forge_latest(endpoint: &str, _key: &VerifyingKey) -> Result<Option<Item>, Failure> {
    let (tx, rx) = mpsc::channel();
    for prefix in std::iter::once("").chain(FORGE_MIRRORS) {
        let (tx, url, prefix) = (tx.clone(), format!("{prefix}{endpoint}"), prefix.to_owned());
        std::thread::spawn(move || {
            let item = fetch(&url, FEED_TIMEOUT, Some(1024 * 1024)).and_then(|body| {
                let text = String::from_utf8(body).map_err(|_| Failure::Invalid)?;
                forge_item(&text, &prefix).ok_or(Failure::Invalid)
            });
            let _ = tx.send(item);
        });
    }
    drop(tx);
    let mut first = None;
    for result in rx {
        match result {
            Ok(item) => return Ok(Some(item)),
            Err(failure) => {
                first.get_or_insert(failure);
            }
        }
    }
    Err(first.unwrap_or(Failure::Invalid))
}

/// 校验 Forge 原版 Tauri minisign 签名（`signature_b64` 是 latest.json 里的 signature 字段）。
///
/// 签名文件为 base64 文本：第一行说明，第二行 74 字节签名结构（算法 + key id + 64 字节
/// Ed25519 签名），第三行 trusted comment，第四行对签名结构 + trusted comment 的全局签名。
/// 算法 `ED` 对 Blake2b-512(文件) 签名，`Ed` 直接对文件签名。
pub(super) fn verify_tauri_signature(
    bytes: &[u8],
    signature_b64: &str,
    key: &VerifyingKey,
) -> Result<(), String> {
    let invalid = || t!("settings-updates-error-signature").to_owned();
    let text = String::from_utf8(decode_base64(signature_b64).ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let mut lines = text.lines();
    let _untrusted = lines.next().ok_or_else(invalid)?;
    let signature_line = lines.next().ok_or_else(invalid)?.trim();
    let trusted_line = lines.next().ok_or_else(invalid)?.trim();
    let global_line = lines.next().ok_or_else(invalid)?.trim();
    let raw = decode_base64(signature_line).ok_or_else(invalid)?;
    if raw.len() != 74 || raw[2..10] != FORGE_KEY_ID {
        return Err(invalid());
    }
    let trusted = trusted_line
        .strip_prefix("trusted comment: ")
        .ok_or_else(invalid)?;
    let message: Vec<u8> = match &raw[..2] {
        b"ED" => Blake2b512::digest(bytes).to_vec(),
        b"Ed" => bytes.to_vec(),
        _ => return Err(invalid()),
    };
    let signature: [u8; 64] = raw[10..74].try_into().map_err(|_| invalid())?;
    let main = key.verify_strict(&message, &Signature::from_bytes(&signature));
    main.map_err(|_| invalid())?;
    let global = decode_base64(global_line).ok_or_else(invalid)?;
    let global: [u8; 64] = global.try_into().map_err(|_| invalid())?;
    // 全局签名覆盖 64 字节 Ed25519 签名正文 + trusted comment 内容（不含前缀）。
    let mut signed = Vec::with_capacity(64 + trusted.len());
    signed.extend_from_slice(&raw[10..74]);
    signed.extend_from_slice(trusted.as_bytes());
    key.verify_strict(&signed, &Signature::from_bytes(&global))
        .map_err(|_| invalid())
}

/// 解码标准 base64，允许 `=` 补齐并忽略空白。
///
/// 出现其他字符时返回 `None`。
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = acc << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// 并发请求各通道的 appcast，返回最先取到的、签名核对通过的内容中签名覆盖的部分。
///
/// 内容须以 `<rss>` 为根元素；所有通道都失败时返回最先失败的原因。
fn race(feeds: &[String], key: &VerifyingKey) -> Result<String, Failure> {
    let (tx, rx) = mpsc::channel();
    for feed in feeds {
        let (tx, feed, key) = (tx.clone(), feed.clone(), *key);
        std::thread::spawn(move || {
            let body = fetch(&feed, FEED_TIMEOUT, None).and_then(|bytes| {
                (signed_part(&bytes, &key).map(<[u8]>::to_vec))
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .filter(|text| text.contains("<rss") && text.contains("</rss>"))
                    .ok_or(Failure::Invalid)
            });
            let _ = tx.send(body);
        });
    }
    drop(tx);
    let mut first = None;
    for body in rx {
        match body {
            Ok(text) => return Ok(text),
            Err(failure) => {
                first.get_or_insert(failure);
            }
        }
    }
    Err(first.unwrap_or(Failure::Invalid))
}

/// appcast 末尾 Sparkle 格式的签名注释所签的内容。
///
/// 注释以 `<!-- sparkle-signatures:` 开头，下一行起是 `edSignature: …`、`length: …`。签名用
/// `key` 核对通过时返回开头的 `length` 个字节；没有签名或核对失败时返回 `None`。
pub fn signed_part<'a>(feed: &'a [u8], key: &VerifyingKey) -> Option<&'a [u8]> {
    const MARK: &[u8] = b"<!-- sparkle-signatures:";
    let at = feed.windows(MARK.len()).rposition(|w| w == MARK)?;
    let comment = std::str::from_utf8(&feed[at + MARK.len()..]).ok()?;
    let comment = &comment[..comment.find("-->")?];
    let field = |name: &str| {
        comment
            .lines()
            .filter_map(|line| line.trim().split_once(':'))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim())
    };
    let signature: [u8; 64] = decode_base64(field("edSignature")?)?.try_into().ok()?;
    let length: usize = field("length")?.parse().ok()?;
    let signed = feed.get(..length).filter(|_| length <= at)?;
    key.verify_strict(signed, &Signature::from_bytes(&signature))
        .ok()
        .map(|()| signed)
}

/// 把 `url` 下载到 `path`：优先使用 `curl`，未安装时使用 `wget`。
///
/// 下载期间每隔 [`PROGRESS_POLL`] 按 `path` 的大小与预期的 `length`（字节）算出已下载的百分比，
/// 交给 `progress`。
///
/// # Errors
///
/// 命令无法运行或下载失败时返回给用户看的原因。
fn download(url: &str, path: &Path, length: u64, progress: &dyn Fn(u8)) -> Result<(), String> {
    let timeout = DOWNLOAD_TIMEOUT.to_string();
    let mut curl = curl();
    let proxied = winc_editor::proxy::configured(&curl);
    let curl = curl
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--max-time", &timeout, "--output"])
        .arg(path)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let (child, wget) = match curl {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let child = wget()
                .args(["--quiet", "--timeout", &timeout, "--output-document"])
                .arg(path)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| t!("settings-updates-error-tool", error = e.to_string()))?;
            (child, true)
        }
        result => {
            let failed = |e: io::Error| t!("settings-updates-error-tool", error = e.to_string());
            (result.map_err(failed)?, false)
        }
    };
    let output = watch(child, path, length, progress).map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(crate::web::failure(&output, wget, proxied).message())
}

/// 等下载命令 `child` 结束，期间按 `path` 的大小报告进度（见 [`download`]），返回命令的输出。
///
/// 两个命令都只在出错时写标准错误，内容很少，结束前不读也不会写满管道。
#[allow(clippy::disallowed_methods, reason = "只访问本机：更新包下载到本机")]
fn watch(
    mut child: Child,
    path: &Path,
    length: u64,
    progress: &dyn Fn(u8),
) -> io::Result<std::process::Output> {
    while child.try_wait()?.is_none() {
        let done = std::fs::metadata(path).map_or(0, |m| m.len());
        progress(percent(done, length));
        std::thread::sleep(PROGRESS_POLL);
    }
    child.wait_with_output()
}

/// 已下载 `done` 字节、共 `length` 字节时的百分比，0 到 100；`length` 为 0 时为 0。
pub(crate) fn percent(done: u64, length: u64) -> u8 {
    if length == 0 {
        return 0;
    }
    u8::try_from(done.min(length) * 100 / length).unwrap_or(100)
}

/// 核对下载的内容：长度与 appcast 中的一致，且签名由 `key` 对应的私钥签出。
///
/// # Errors
///
/// 长度或签名不符时返回错误信息。
fn verify(item: &Item, bytes: &[u8], key: &VerifyingKey) -> Result<(), String> {
    if let Some(signature) = &item.tauri_signature {
        return verify_tauri_signature(bytes, signature, key);
    }
    if bytes.len() as u64 != item.length {
        return Err(t!(
            "settings-updates-error-size",
            expected = item.length as usize,
            actual = bytes.len()
        ));
    }
    key.verify_strict(bytes, &Signature::from_bytes(&item.signature))
        .map_err(|_| t!("settings-updates-error-signature").to_owned())
}

/// 无法写入更新包存放的目录 `dir` 时给用户看的原因。
fn cannot_write(dir: &Path, error: &io::Error) -> String {
    let path = dir.display().to_string();
    t!(
        "settings-updates-error-write",
        path = path,
        error = error.to_string()
    )
}

/// 返回 appcast 中本机架构 `arch`（如 `x86_64`）上版本号最大的一项。
///
/// 没有匹配的更新项或格式不符合时返回 `None`。
///
/// 每项一个 `enclosure`：`sparkle:os` 为本平台（`platform` 模块的 `OS`），`arch` 为架构，
/// `length` 和 `sparkle:edSignature`。
pub fn newest(xml: &str, arch: &str) -> Option<Item> {
    #[cfg(windows)]
    let installer = platform::current_kind().map(|kind| kind.name());
    #[cfg(not(windows))]
    let installer = None;
    newest_for_installer(xml, arch, installer)
}

/// 按架构和安装类型筛选更新包；不需要安装包的平台不指定安装类型。
fn newest_for_installer(xml: &str, arch: &str, installer: Option<&str>) -> Option<Item> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let items = doc.descendants().filter(|n| n.has_tag_name("item"));
    let parsed = items.filter_map(|node| {
        let text = |name: &str| {
            node.children()
                .find(|c| c.has_tag_name((SPARKLE, name)))
                .and_then(|c| c.text())
                .map(str::trim)
        };
        let version = text("shortVersionString").or_else(|| text("version"))?;
        let enclosure = node.children().find(|c| {
            c.has_tag_name("enclosure")
                && c.attribute((SPARKLE, "os")) == Some(platform::OS)
                && c.attribute("arch") == Some(arch)
                && installer.is_none_or(|kind| c.attribute("installer") == Some(kind))
        })?;
        let signature = enclosure.attribute((SPARKLE, "edSignature"))?;
        Some(Item {
            version: version.to_owned(),
            url: enclosure.attribute("url")?.to_owned(),
            length: enclosure.attribute("length")?.parse().ok()?,
            signature: decode_base64(signature)?.try_into().ok()?,
            tauri_signature: None,
        })
    });
    parsed.max_by(|a, b| winc_config::compare_versions(&a.version, &b.version))
}

/// 判断 `version` 是否比 `current` 新，比较包含 `SemVer` 预发布优先级。
pub fn newer(version: &str, current: &str) -> bool {
    winc_config::compare_versions(version, current).is_gt()
}

/// 是否由安装程序装在当前用户之下（NSIS 安装包）；MSI 装在全机之下，便携版没有安装。
#[cfg(windows)]
pub(crate) fn installed_per_user() -> bool {
    matches!(installer::current_kind(), Some(installer::Kind::Nsis))
}

#[cfg(unix)]
mod appimage;
#[cfg(windows)]
mod installer;
#[cfg(test)]
mod tests;
