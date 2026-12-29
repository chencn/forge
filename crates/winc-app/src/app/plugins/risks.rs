//! 插件安全风险清单（Ed25519 验签）与恶意插件举报提交。

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use winc_config::plugin::{Constraints, Input, InputType};
use winc_config::{Json, PluginSource};
use winc_i18n::t;

use super::code::base64;
use super::inputs::{PluginFieldKind, PluginInputField, PluginInputMode};
use super::registry::{self, Entry};
use super::*;
use crate::app::AlertButton;

const DEFAULT_PUBLIC_KEY: &str = "KpJfThLq59MK2ta3TqhJYJSSlAeTsq0pcDmD164jgEA=";
const DEFAULT_FEED_URL: &str = "https://api.winc.si/plugins/v1/risks.json";
const DEFAULT_REPORT_URL: &str = "https://api.winc.si/api/v1/plugins/reports";
const CACHE_FILE: &str = "risks.json";
const MAX_FEED_BYTES: usize = 2 * 1024 * 1024;
const MAX_REPORT_BYTES: usize = 12 * 1024;
pub(super) const MAX_REPORT_DESC_CHARS: usize = 1500;
const REFRESH_INTERVAL: Duration = Duration::from_secs(15 * 60);
const REQUEST_TIMEOUT: &str = "10";
const CONNECT_TIMEOUT: &str = "5";
const MAX_REASON_CHARS: usize = 400;

/// 风险规则的处理动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RiskAction {
    /// 提醒用户风险，经二次确认后仍可继续。
    Warn,
    /// 明确阻止安装、启用并禁用已安装版本。
    Block,
}

/// 单条风险规则的匹配范围。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RiskScope {
    Plugin {
        id: String,
    },
    Repository {
        repository: String,
    },
    Commit {
        repository: String,
        commit: String,
        /// 相对仓库根目录的路径，区分大小写；仓库根目录为空串。
        path: String,
    },
    Sha256 {
        sha256: String,
    },
}

/// 已通过签名校验的一条风险规则。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RiskRule {
    scope: RiskScope,
    action: RiskAction,
    reason: String,
}

/// 命中风险清单的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RiskMatch {
    pub(super) action: RiskAction,
    pub(super) reason: String,
}

/// 经过签名与有效期验证的风险清单快照。
#[derive(Debug, Clone)]
struct RiskFeed {
    issued_at: i64,
    expires_at: i64,
    rules: Vec<RiskRule>,
}

/// 用于匹配风险清单的插件特征。
#[derive(Debug, Default)]
struct RiskQuery<'a> {
    plugin_id: Option<&'a str>,
    repository: Option<&'a str>,
    commit: Option<&'a str>,
    /// 仓库根目录为空串。
    path: Option<&'a str>,
    archive_sha256: Option<&'a str>,
}

/// 举报目标的固定快照，打开对话框时记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportTarget {
    pub(crate) plugin_id: String,
    pub(crate) plugin_name: String,
    pub(crate) version: Option<String>,
    pub(crate) repository: String,
    pub(crate) commit: String,
    pub(crate) path: Option<String>,
}

/// 用户在风险警告对话框中选择继续后要执行的操作。
#[derive(Debug)]
pub enum RiskProceed {
    /// 继续安装市场条目。
    InstallCommunity { id: String, commit: String },
    /// 继续安装已准备好的插件包。
    InstallPrepared(Box<InstallPlugin>),
    /// 继续开启已安装的插件。
    EnableInstalled { index: usize, id: String },
}

#[derive(Default)]
struct RiskStore {
    loaded_disk: bool,
    feed: Option<RiskFeed>,
    last_attempt: Option<Instant>,
    in_flight: bool,
}

static STORE: OnceLock<RwLock<RiskStore>> = OnceLock::new();

fn store() -> &'static RwLock<RiskStore> {
    STORE.get_or_init(|| RwLock::new(RiskStore::default()))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn verifying_key() -> Option<VerifyingKey> {
    let runtime = std::env::var("WINC_RISK_PUBLIC_KEY").ok();
    let encoded = runtime
        .as_deref()
        .or(option_env!("WINC_RISK_PUBLIC_KEY"))
        .unwrap_or(DEFAULT_PUBLIC_KEY)
        .trim();
    let raw = base64::decode(encoded)?;
    let bytes: [u8; 32] = raw.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn resolve_endpoint(
    env_key: &str,
    compile_val: Option<&'static str>,
    fallback: &'static str,
) -> Option<(String, &'static str)> {
    let runtime = std::env::var(env_key).ok();
    let url = runtime.as_deref().or(compile_val).unwrap_or(fallback);
    crate::web::resolve_endpoint(url)
}

fn cache_path() -> Option<PathBuf> {
    winc_config::files::cache_dir().map(|dir| dir.join(CACHE_FILE))
}

/// 解析顶层 JSON 对象并切出 `"payload"` 字段对应的原始对象字节（含外层 `{}`）。
fn extract_payload_raw_bytes(body: &[u8]) -> Option<&[u8]> {
    let skip_ws = |mut i: usize| {
        while i < body.len() && matches!(body[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    };
    let scan_string = |start: usize| -> Option<usize> {
        if *body.get(start)? != b'"' {
            return None;
        }
        let mut i = start + 1;
        while i < body.len() {
            match body[i] {
                b'\\' => i += 2,
                b'"' => return Some(i + 1),
                0..=0x1f => return None,
                _ => i += 1,
            }
        }
        None
    };
    let scan_value = |start: usize| -> Option<usize> {
        let i = skip_ws(start);
        match *body.get(i)? {
            b'"' => scan_string(i),
            b'{' | b'[' => {
                let mut depth = 0usize;
                let mut j = i;
                while j < body.len() {
                    match body[j] {
                        b'"' => j = scan_string(j)?,
                        b'{' | b'[' => {
                            depth += 1;
                            j += 1;
                        }
                        b'}' | b']' => {
                            depth = depth.checked_sub(1)?;
                            j += 1;
                            if depth == 0 {
                                return Some(j);
                            }
                        }
                        _ => j += 1,
                    }
                }
                None
            }
            _ => {
                let mut j = i;
                while j < body.len()
                    && !matches!(body[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
                {
                    j += 1;
                }
                (j > i).then_some(j)
            }
        }
    };

    let mut i = skip_ws(0);
    if *body.get(i)? != b'{' {
        return None;
    }
    i = skip_ws(i + 1);
    if *body.get(i)? == b'}' {
        return None;
    }
    let mut found = None;
    loop {
        let key_end = scan_string(i)?;
        let key_slice = std::str::from_utf8(&body[i..key_end]).ok()?;
        let key = Json::parse(key_slice)?.as_str()?.to_owned();
        i = skip_ws(key_end);
        if *body.get(i)? != b':' {
            return None;
        }
        let val_start = skip_ws(i + 1);
        let val_end = scan_value(val_start)?;
        if key == "payload" {
            if *body.get(val_start)? != b'{' || found.is_some() {
                return None;
            }
            found = Some(&body[val_start..val_end]);
        }
        i = skip_ws(val_end);
        match *body.get(i)? {
            b',' => i = skip_ws(i + 1),
            b'}' => {
                let tail = skip_ws(i + 1);
                return (tail == body.len()).then_some(found).flatten();
            }
            _ => return None,
        }
    }
}

/// 解析 RFC3339 时间戳为 Unix 秒。
fn parse_rfc3339(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = b.get(range)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year = num(0..4)?;
    let month = num(5..7)?;
    let day = num(8..10)?;
    let hour = num(11..13)?;
    let min = num(14..16)?;
    let sec = num(17..19)?;
    if !(1..=12).contains(&month) || !(0..=23).contains(&hour) || !(0..=59).contains(&min) {
        return None;
    }
    if !(0..=60).contains(&sec) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let frac_start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == frac_start {
            return None;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0i64,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let oh = num(i + 1..i + 3)?;
            let om = num(i + 4..i + 6)?;
            if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
                return None;
            }
            let secs = oh * 3600 + om * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    // Howard Hinnant civil-from/to-days 算法：将公历日期转换为 1970-01-01 起的天数。
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec - offset)
}

/// 从 URL 或 `owner/repo` 文本中提取小写 GitHub `owner/repo`。
pub(super) fn github_repo_from_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://github.com/") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://github.com/") {
        r
    } else if let Some(r) = trimmed.strip_prefix("git@github.com:") {
        r
    } else if trimmed.contains("://") || trimmed.contains(':') {
        return None;
    } else {
        trimmed
    };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    if name.contains('/') {
        return None;
    }
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}").to_ascii_lowercase())
}

fn parse_rule(item: &Json) -> Option<RiskRule> {
    let action = match item.get("action")?.as_str()? {
        "warn" => RiskAction::Warn,
        "block" => RiskAction::Block,
        _ => return None,
    };
    let scope = match item.get("scope")?.as_str()? {
        "plugin" => {
            let id = item.get("pluginId")?.as_str()?;
            if id.is_empty() {
                return None;
            }
            RiskScope::Plugin { id: id.to_owned() }
        }
        "repository" => RiskScope::Repository {
            repository: github_repo_from_url(item.get("repository")?.as_str()?)?,
        },
        "commit" => {
            let repository = github_repo_from_url(item.get("repository")?.as_str()?)?;
            let commit = item.get("commit")?.as_str()?;
            if !registry::hex(commit, 40) {
                return None;
            }
            let path = item.get("path").and_then(Json::as_str).unwrap_or("");
            RiskScope::Commit {
                repository,
                commit: commit.to_owned(),
                path: path.to_owned(),
            }
        }
        "sha256" => {
            let sha256 = item.get("sha256")?.as_str()?;
            if !registry::hex(sha256, 64) {
                return None;
            }
            RiskScope::Sha256 {
                sha256: sha256.to_owned(),
            }
        }
        _ => return None,
    };
    let raw_reason = item.get("reason").and_then(Json::as_str).unwrap_or("");
    let reason = registry::sanitize_plain_text(raw_reason, MAX_REASON_CHARS);
    Some(RiskRule {
        scope,
        action,
        reason,
    })
}

fn parse_and_verify(
    body: &[u8],
    key: &VerifyingKey,
    now: i64,
    prev_issued_at: Option<i64>,
) -> Option<RiskFeed> {
    if body.len() > MAX_FEED_BYTES {
        return None;
    }
    let raw_payload = extract_payload_raw_bytes(body)?;
    let root = Json::parse(std::str::from_utf8(body).ok()?)?;
    let sig_b64 = root.get("signature")?.as_str()?;
    let sig_bytes: [u8; 64] = base64::decode(sig_b64)?.try_into().ok()?;
    let signature = Signature::from_bytes(&sig_bytes);
    key.verify_strict(raw_payload, &signature).ok()?;

    let payload = Json::parse(std::str::from_utf8(raw_payload).ok()?)?;
    if payload.get("schemaVersion").and_then(Json::as_number) != Some(1.0) {
        return None;
    }
    let issued_at = parse_rfc3339(payload.get("issuedAt")?.as_str()?)?;
    let expires_at = parse_rfc3339(payload.get("expiresAt")?.as_str()?)?;
    if issued_at > expires_at || now >= expires_at {
        return None;
    }
    if prev_issued_at.is_some_and(|prev| issued_at < prev) {
        return None;
    }
    let rules = payload
        .get("rules")?
        .as_array()?
        .iter()
        .filter_map(parse_rule)
        .collect();
    Some(RiskFeed {
        issued_at,
        expires_at,
        rules,
    })
}

fn resolved_reason(action: RiskAction, raw: &str) -> String {
    if !raw.is_empty() {
        return raw.to_owned();
    }
    match action {
        RiskAction::Block => t!("settings-plugin-blocked").to_owned(),
        RiskAction::Warn => t!("settings-plugin-risk-market-warn").to_owned(),
    }
}

fn match_rules(rules: &[RiskRule], query: &RiskQuery<'_>) -> Option<RiskMatch> {
    let repo = query.repository.and_then(github_repo_from_url);
    let mut matched_warn: Option<&RiskRule> = None;
    for rule in rules {
        let hits = match &rule.scope {
            RiskScope::Plugin { id } => query.plugin_id == Some(id.as_str()),
            RiskScope::Repository { repository } => repo.as_deref() == Some(repository.as_str()),
            RiskScope::Commit {
                repository,
                commit,
                path,
            } => {
                repo.as_deref() == Some(repository.as_str())
                    && query.commit == Some(commit.as_str())
                    && query.path.unwrap_or("") == path.as_str()
            }
            RiskScope::Sha256 { sha256 } => query.archive_sha256 == Some(sha256.as_str()),
        };
        if !hits {
            continue;
        }
        if rule.action == RiskAction::Block {
            return Some(RiskMatch {
                action: RiskAction::Block,
                reason: resolved_reason(RiskAction::Block, &rule.reason),
            });
        }
        if matched_warn.is_none() {
            matched_warn = Some(rule);
        }
    }
    matched_warn.map(|rule| RiskMatch {
        action: RiskAction::Warn,
        reason: resolved_reason(RiskAction::Warn, &rule.reason),
    })
}

#[allow(clippy::disallowed_methods, reason = "读取本地风险清单缓存")]
fn load_disk_cache() -> Option<RiskFeed> {
    if cfg!(test) {
        return None;
    }
    let path = cache_path()?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FEED_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let key = verifying_key()?;
    parse_and_verify(&bytes, &key, now_unix(), None)
}

fn save_disk_cache(bytes: &[u8]) {
    if cfg!(test) || bytes.len() > MAX_FEED_BYTES {
        return;
    }
    if let Some(path) = cache_path() {
        let _ = winc_config::files::write_private(&path, bytes);
    }
}

fn ensure_loaded(guard: &mut RiskStore) {
    if !guard.loaded_disk {
        guard.loaded_disk = true;
        if let Some(feed) = load_disk_cache() {
            guard.feed = Some(feed);
        }
    }
}

fn match_query(query: &RiskQuery<'_>) -> Option<RiskMatch> {
    let now = now_unix();
    let needs_load = store().read().map(|g| !g.loaded_disk).unwrap_or(false);
    if needs_load && let Ok(mut g) = store().write() {
        ensure_loaded(&mut g);
    }
    let g = store().read().ok()?;
    let feed = g.feed.as_ref()?;
    if now >= feed.expires_at {
        return None;
    }
    match_rules(&feed.rules, query)
}

pub(super) fn match_entry(entry: &Entry) -> Option<RiskMatch> {
    match_query(&RiskQuery {
        plugin_id: Some(&entry.id),
        repository: Some(&entry.repository),
        commit: Some(&entry.commit),
        path: Some(&entry.path),
        archive_sha256: None,
    })
}

fn match_plugin(
    id: &str,
    source: Option<&PluginSource>,
    archive_sha256: Option<&str>,
) -> Option<RiskMatch> {
    let (repo, commit, path) = match source {
        Some(source) => (
            Some(source.url.as_str()),
            Some(source.commit.as_str()),
            Some(source.path.as_deref().unwrap_or("")),
        ),
        None => (None, None, None),
    };
    match_query(&RiskQuery {
        plugin_id: Some(id),
        repository: repo,
        commit,
        path,
        archive_sha256,
    })
}

pub(super) fn match_installed(id: &str, source: Option<&PluginSource>) -> Option<RiskMatch> {
    match_plugin(id, source, None)
}

pub(super) fn match_prepared(plugin: &InstallPlugin) -> Option<RiskMatch> {
    match_plugin(
        &plugin.id,
        plugin.git_source.as_ref(),
        plugin.archive_sha256.as_deref(),
    )
}

pub(super) fn is_blocked(id: &str, source: Option<&PluginSource>) -> bool {
    match_installed(id, source).is_some_and(|m| m.action == RiskAction::Block)
}

fn risk_curl(proto: &str) -> std::process::Command {
    let mut cmd = crate::web::curl();
    if proto == "=http" {
        cmd.args(["--noproxy", "127.0.0.1,localhost,::1"]);
    }
    cmd.args([
        "--silent",
        "--show-error",
        "--max-time",
        REQUEST_TIMEOUT,
        "--connect-timeout",
        CONNECT_TIMEOUT,
        "--max-redirs",
        "0",
        "--proto",
        proto,
    ]);
    cmd
}

fn fetch_feed_bytes(url: &str, proto: &str) -> Option<Vec<u8>> {
    let mut cmd = risk_curl(proto);
    cmd.args(["--fail", "--max-filesize"])
        .arg(MAX_FEED_BYTES.to_string())
        .args(["--", url]);
    let output = crate::web::run_bounded(&mut cmd, MAX_FEED_BYTES as u64, None).ok()?;
    if !output.status.success() || output.stdout.len() > MAX_FEED_BYTES {
        return None;
    }
    Some(output.stdout)
}

pub(super) fn refresh_async(force: bool, proxy: Option<crate::winc::WindowProxy>) {
    if cfg!(test) {
        return;
    }
    let Some((url, proto)) = resolve_endpoint(
        "WINC_RISK_FEED_URL",
        option_env!("WINC_RISK_FEED_URL"),
        DEFAULT_FEED_URL,
    ) else {
        return;
    };
    let Some(key) = verifying_key() else {
        return;
    };
    let prev_issued_at = {
        let Ok(mut g) = store().write() else {
            return;
        };
        ensure_loaded(&mut g);
        if g.in_flight {
            return;
        }
        if !force
            && g.last_attempt
                .is_some_and(|t| t.elapsed() < REFRESH_INTERVAL)
        {
            return;
        }
        g.in_flight = true;
        g.last_attempt = Some(Instant::now());
        g.feed.as_ref().map(|f| f.issued_at)
    };
    winc_editor::background::spawn_blocking(move || {
        let updated = fetch_feed_bytes(&url, proto).and_then(|bytes| {
            let feed = parse_and_verify(&bytes, &key, now_unix(), prev_issued_at)?;
            Some((bytes, feed))
        });
        let changed = if let Ok(mut g) = store().write() {
            g.in_flight = false;
            if let Some((bytes, feed)) = updated {
                let prev = g.feed.as_ref().map(|f| f.issued_at);
                if prev.is_none_or(|p| feed.issued_at >= p) {
                    save_disk_cache(&bytes);
                    g.feed = Some(feed);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if changed && let Some(proxy) = proxy {
            let _ = proxy.send_event(UserEvent::RiskFeedLoaded);
        }
    });
}

fn submit_report_http(
    target: ReportTarget,
    category: String,
    description: String,
) -> Result<(), String> {
    let (url, proto) = resolve_endpoint(
        "WINC_REPORT_ENDPOINT",
        option_env!("WINC_REPORT_ENDPOINT"),
        DEFAULT_REPORT_URL,
    )
    .ok_or_else(|| t!("net-invalid").to_owned())?;
    let mut fields = vec![
        ("pluginId", Json::String(target.plugin_id)),
        ("repository", Json::String(target.repository)),
        ("commit", Json::String(target.commit)),
        ("category", Json::String(category)),
        ("description", Json::String(description)),
    ];
    if let Some(version) = target.version.filter(|v| !v.is_empty()) {
        fields.push(("version", Json::String(version)));
    }
    if let Some(path) = target.path.filter(|p| !p.is_empty()) {
        fields.push(("path", Json::String(path)));
    }
    let body = Json::object(fields).compact();
    if body.len() > MAX_REPORT_BYTES {
        return Err(t!("settings-plugin-report-too-long").to_owned());
    }
    const MAX_REPORT_RESPONSE_BYTES: u64 = 16 * 1024;
    let mut cmd = risk_curl(proto);
    let proxied = winc_editor::proxy::configured(&cmd);
    cmd.args([
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
        "-w",
        "\n%{http_code}",
        "--",
    ])
    .arg(&url);
    let output =
        crate::web::run_bounded(&mut cmd, MAX_REPORT_RESPONSE_BYTES, Some(body.as_bytes()))
            .map_err(|e| e.to_string())?;
    if output.stdout.len() as u64 > MAX_REPORT_RESPONSE_BYTES {
        return Err(t!("net-invalid").to_owned());
    }
    if !output.status.success() {
        return Err(crate::web::failure(&output, false, proxied).message());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (resp_body, code_str) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    if (200..=299).contains(&status) {
        return Ok(());
    }
    if status == 429 {
        return Err(t!("settings-plugin-report-rate-limited").to_owned());
    }
    let server_msg = Json::parse(resp_body.trim())
        .and_then(|j| {
            j.get("error")
                .or_else(|| j.get("message"))
                .and_then(Json::as_str)
                .map(|s| registry::sanitize_plain_text(s, 200))
        })
        .filter(|s| !s.is_empty());
    Err(server_msg.unwrap_or_else(|| format!("HTTP {status}")))
}

pub(super) fn report_target_for_installed(
    plugin: &InstalledPlugin,
    state: &State,
) -> Option<ReportTarget> {
    if plugin.development {
        return None;
    }
    let manifest = plugin.manifest.as_ref().ok()?;
    let source = state.plugin_source(&manifest.id)?;
    let repository = github_repo_from_url(&source.url)?;
    if !registry::hex(&source.commit, 40) {
        return None;
    }
    Some(ReportTarget {
        plugin_id: manifest.id.clone(),
        plugin_name: manifest.name.clone(),
        version: Some(manifest.version.clone()),
        repository,
        commit: source.commit.clone(),
        path: source.path.clone().filter(|p| !p.is_empty()),
    })
}

fn build_report_fields() -> Vec<PluginInputField> {
    let category_spec = Input {
        key: "category".into(),
        title: t!("settings-plugin-report-category").into(),
        description: String::new(),
        kind: InputType::Choice,
        default: Some(Json::String("malware".into())),
        required: true,
        remember: false,
        placeholder: String::new(),
        constraints: Constraints::default(),
        options: vec![
            "malware".into(),
            "privacy".into(),
            "permissions".into(),
            "impersonation".into(),
            "other".into(),
        ],
        option_labels: vec![
            t!("settings-plugin-report-cat-malware").into(),
            t!("settings-plugin-report-cat-privacy").into(),
            t!("settings-plugin-report-cat-permissions").into(),
            t!("settings-plugin-report-cat-impersonation").into(),
            t!("settings-plugin-report-cat-other").into(),
        ],
        extensions: Vec::new(),
        flag: None,
        discover: None,
    };
    let category = PluginInputField::new(
        PluginFieldKind::Input,
        category_spec,
        Some(&Json::String("malware".into())),
        Some(Json::String("malware".into())),
        false,
    );
    let desc_spec = Input {
        key: "description".into(),
        title: t!("settings-plugin-report-desc").into(),
        description: String::new(),
        kind: InputType::Text,
        default: None,
        required: true,
        remember: false,
        placeholder: t!("settings-plugin-report-desc-placeholder").into(),
        constraints: Constraints::default(),
        options: Vec::new(),
        option_labels: Vec::new(),
        extensions: Vec::new(),
        flag: None,
        discover: None,
    };
    let mut description = PluginInputField::new(
        PluginFieldKind::Input,
        desc_spec,
        Some(&Json::String(String::new())),
        None,
        false,
    )
    .into_multiline();
    description.valid = false;
    Vec::from([category, description])
}

impl App {
    pub(in crate::app) fn refresh_risk_feed(&mut self, force: bool) {
        if !self.plugins_enabled() {
            return;
        }
        refresh_async(force, self.link.proxy.clone());
    }

    pub(in crate::app) fn risk_feed_loaded(&mut self) {
        if !self.plugins_enabled() {
            return;
        }
        self.link
            .shared
            .request(crate::winc::Request::RiskFeedLoaded(self.link.key));
        self.refresh_plugins();
        self.enforce_installed_risks();
    }

    /// 扫描已安装的启用中非开发插件，若命中 `Block` 且本会话尚未告警，则弹出阻止提示并提供移除选项。
    pub(super) fn enforce_installed_risks(&mut self) {
        if !self.plugins_enabled() {
            return;
        }
        let target = (|| {
            let plugins = self.plugins.as_ref()?;
            let catalog = plugins.catalog.as_ref()?;
            for installed in &catalog.plugins {
                if installed.development {
                    continue;
                }
                let Ok(manifest) = &installed.manifest else {
                    continue;
                };
                if plugins.risk_warned.contains(&manifest.id) {
                    continue;
                }
                let active_global = self.config.plugins_active.get(&manifest.id) == Some(&true);
                let active_project = plugins
                    .project
                    .as_ref()
                    .is_some_and(|p| p.active.get(&manifest.id) == Some(&true));
                if !active_global && !active_project {
                    continue;
                }
                let source = self.state.plugin_source(&manifest.id);
                if let Some(hit) = match_installed(&manifest.id, source)
                    && hit.action == RiskAction::Block
                {
                    return Some((
                        manifest.id.clone(),
                        installed.name().to_owned(),
                        hit.reason,
                        installed.folder.clone(),
                    ));
                }
            }
            None
        })();
        let Some((id, name, reason, folder)) = target else {
            return;
        };
        if self.show_risk_blocked_installed(&name, &reason, folder)
            && let Some(plugins) = self.plugins.as_mut()
        {
            plugins.risk_warned.insert(id);
        }
    }

    pub(super) fn show_risk_blocked_install(&mut self, name: &str, reason: &str) -> bool {
        let title = t!("settings-plugin-risk-blocked-title", name = name);
        let detail = t!("settings-plugin-risk-blocked-install", reason = reason);
        let buttons = vec![AlertButton::cancel(t!("common-close"))];
        self.show_alert(&title, &detail, buttons, None, |_, _| None)
    }

    pub(super) fn show_risk_blocked_installed(
        &mut self,
        name: &str,
        reason: &str,
        folder: PathBuf,
    ) -> bool {
        let title = t!("settings-plugin-risk-blocked-title", name = name);
        let detail = t!("settings-plugin-risk-blocked-installed", reason = reason);
        let buttons = vec![
            AlertButton::destructive(t!("settings-plugin-risk-remove")),
            AlertButton::cancel(t!("common-close")),
        ];
        self.show_alert(&title, &detail, buttons, None, move |index, _| {
            (index == 0).then(|| UserEvent::PluginRemove(folder.clone()))
        })
    }

    pub(super) fn show_risk_warning_dialog(
        &mut self,
        name: &str,
        reason: &str,
        installing: bool,
        sequenced: bool,
        proceed: RiskProceed,
    ) -> bool {
        let title = t!("settings-plugin-risk-warning-title", name = name);
        let (detail, action_label) = if installing {
            (
                t!("settings-plugin-risk-warning-install", reason = reason),
                t!("settings-plugin-risk-install-anyway"),
            )
        } else {
            (
                t!("settings-plugin-risk-warning-enable", reason = reason),
                t!("settings-plugin-risk-enable-anyway"),
            )
        };
        let slot = std::sync::Mutex::new(Some(proceed));
        let buttons = vec![
            AlertButton::destructive(action_label),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(&title, &detail, buttons, None, move |index, _| {
            if index == 0 {
                slot.lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .map(|p| UserEvent::PluginRiskConfirmed(Box::new(p)))
            } else {
                sequenced.then_some(UserEvent::PluginUpdateNext)
            }
        })
    }

    pub(in crate::app) fn confirm_plugin_risk(&mut self, proceed: RiskProceed) {
        if !self.plugins_enabled() {
            return;
        }
        match proceed {
            RiskProceed::InstallCommunity { id, commit } => {
                let entry = self
                    .latest_registry()
                    .and_then(|index| index.entry(&id))
                    .filter(|entry| entry.commit == commit)
                    .cloned();
                let Some(entry) = entry else {
                    return;
                };
                if !self.community_action(&entry).can_install() {
                    return;
                }
                if let Some(hit) = match_entry(&entry)
                    && hit.action == RiskAction::Block
                {
                    let name = entry.name(crate::current_locale()).to_owned();
                    self.show_risk_blocked_install(&name, &hit.reason);
                    return;
                }
                self.install_registry_plugin_confirmed(entry);
            }
            RiskProceed::InstallPrepared(mut plugin) => {
                if let Some(hit) = match_prepared(&plugin)
                    && hit.action == RiskAction::Block
                {
                    self.show_risk_blocked_install(&plugin.name, &hit.reason);
                    if self.plugin_update_confirming(&plugin.id) {
                        self.next_plugin_update();
                    }
                    return;
                }
                plugin.risk_confirmed = true;
                self.plugin_prepared(Ok(*plugin));
            }
            RiskProceed::EnableInstalled { index, id } => {
                let valid = self
                    .plugin_at(index)
                    .and_then(|p| p.manifest.as_ref().ok())
                    .is_some_and(|m| m.id == id);
                if !valid {
                    return;
                }
                if let Some(hit) = match_installed(&id, self.state.plugin_source(&id))
                    && hit.action == RiskAction::Block
                {
                    if let Some(plugin) = self.plugin_at(index) {
                        let name = plugin.name().to_owned();
                        let folder = plugin.folder.clone();
                        self.show_risk_blocked_installed(&name, &hit.reason, folder);
                    }
                    return;
                }
                self.apply_plugin_switch(index, true);
            }
        }
    }

    fn open_report_dialog(&mut self, target: ReportTarget) {
        let fields = build_report_fields();
        self.show_plugin_input_dialog(
            target.plugin_id.clone(),
            target.plugin_name.clone(),
            t!("settings-plugin-report-title").to_owned(),
            PluginInputMode::Report(Box::new(target)),
            None,
            None,
            fields,
            false,
            false,
        );
    }

    pub(in crate::app) fn open_report_plugin_dialog(&mut self, path: &Path) {
        if !self.plugins_enabled() {
            return;
        }
        let Some(target) = self
            .plugin_in(path)
            .and_then(|plugin| report_target_for_installed(plugin, &self.state))
        else {
            return;
        };
        self.open_report_dialog(target);
    }

    pub(in crate::app) fn open_report_community_plugin_dialog(&mut self, index: usize) {
        if !self.plugins_enabled() {
            return;
        }
        let Some(entry) = self.community_plugin_at(index) else {
            return;
        };
        let Some(repository) = github_repo_from_url(&entry.repository) else {
            return;
        };
        self.open_report_dialog(ReportTarget {
            plugin_id: entry.id.clone(),
            plugin_name: entry.name(crate::current_locale()).to_owned(),
            version: Some(entry.version.clone()),
            repository,
            commit: entry.commit.clone(),
            path: (!entry.path.is_empty()).then(|| entry.path.clone()),
        });
    }

    pub(in crate::app) fn submit_plugin_report(
        &mut self,
        target: ReportTarget,
        category: String,
        description: String,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        let plugins = self.plugins.get_or_insert_with(Box::default);
        if plugins.report_busy {
            self.notify(NoticeKind::Info, t!("settings-plugin-report-busy"));
            return;
        }
        plugins.report_busy = true;
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let result = submit_report_http(target, category, description);
                let _ = proxy.send_event(UserEvent::PluginReportFinished(result));
            });
        } else {
            let result = submit_report_http(target, category, description);
            self.plugin_report_finished(result);
        }
    }

    pub(in crate::app) fn plugin_report_finished(&mut self, result: Result<(), String>) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.report_busy = false;
        }
        match result {
            Ok(()) => self.notify(NoticeKind::Info, t!("settings-plugin-report-sent")),
            Err(reason) => self.notify(
                NoticeKind::Error,
                t!("settings-plugin-report-failed", reason = reason.as_str()),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed_feed(key: &SigningKey, payload: &str) -> Vec<u8> {
        let sig = key.sign(payload.as_bytes());
        format!(
            "{{\"payload\":{payload},\"signature\":\"{}\"}}",
            base64::encode(&sig.to_bytes())
        )
        .into_bytes()
    }

    #[test]
    fn verifies_signature_rejects_tamper_expiry_and_rollback() {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let verifying = signing.verifying_key();
        let wrong = SigningKey::from_bytes(&[9u8; 32]).verifying_key();
        let payload = r#"{"schemaVersion":1,"issuedAt":"2026-12-26T12:00:00Z","expiresAt":"2026-12-27T12:00:00Z","rules":[{"scope":"plugin","action":"block","reason":"bad","pluginId":"evil.one"}]}"#;
        let now = parse_rfc3339("2026-12-26T13:00:00Z").unwrap();

        let body = signed_feed(&signing, payload);
        let feed = parse_and_verify(&body, &verifying, now, None).unwrap();
        assert_eq!(feed.rules.len(), 1);
        assert!(parse_and_verify(&body, &wrong, now, None).is_none());

        // 篡改 payload 中的任意字节后验签必须失败。
        let tampered = String::from_utf8(body.clone())
            .unwrap()
            .replace("evil.one", "evil.two");
        assert!(parse_and_verify(tampered.as_bytes(), &verifying, now, None).is_none());

        // 过期必须拒绝。
        let expired_now = parse_rfc3339("2026-12-27T12:00:00Z").unwrap();
        assert!(parse_and_verify(&body, &verifying, expired_now, None).is_none());

        // 防回滚：issuedAt 早于已缓存版本必须拒绝。
        let newer = parse_rfc3339("2026-12-26T12:00:01Z").unwrap();
        assert!(parse_and_verify(&body, &verifying, now, Some(newer)).is_none());
    }

    #[test]
    fn matches_all_four_scopes_and_block_overrides_warn() {
        let commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let sha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let rules = vec![
            RiskRule {
                scope: RiskScope::Plugin {
                    id: "acme.warn".into(),
                },
                action: RiskAction::Warn,
                reason: "plugin warning".into(),
            },
            RiskRule {
                scope: RiskScope::Repository {
                    repository: "acme/evil-repo".into(),
                },
                action: RiskAction::Block,
                reason: "repo blocked".into(),
            },
            RiskRule {
                scope: RiskScope::Commit {
                    repository: "acme/multi".into(),
                    commit: commit.into(),
                    path: "plugins/CaseSensitive".into(),
                },
                action: RiskAction::Block,
                reason: "commit blocked".into(),
            },
            RiskRule {
                scope: RiskScope::Sha256 { sha256: sha.into() },
                action: RiskAction::Block,
                reason: "sha blocked".into(),
            },
        ];

        // 同一目标同时命中 warn 和 block 时，block 优先。
        let both = match_rules(
            &rules,
            &RiskQuery {
                plugin_id: Some("acme.warn"),
                repository: Some("https://github.com/Acme/Evil-Repo.git"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(both.action, RiskAction::Block);
        assert_eq!(both.reason, "repo blocked");

        // commit 作用域的 path 区分大小写。
        assert!(
            match_rules(
                &rules,
                &RiskQuery {
                    repository: Some("Acme/Multi"),
                    commit: Some(commit),
                    path: Some("plugins/casesensitive"),
                    ..Default::default()
                },
            )
            .is_none()
        );
        assert_eq!(
            match_rules(
                &rules,
                &RiskQuery {
                    repository: Some("Acme/Multi"),
                    commit: Some(commit),
                    path: Some("plugins/CaseSensitive"),
                    ..Default::default()
                },
            )
            .unwrap()
            .action,
            RiskAction::Block
        );

        // sha256 精确匹配压缩包摘要。
        assert_eq!(
            match_rules(
                &rules,
                &RiskQuery {
                    archive_sha256: Some(sha),
                    ..Default::default()
                },
            )
            .unwrap()
            .action,
            RiskAction::Block
        );
    }
}
