//! 市场索引和固定提交的源码归档。索引是唯一的版本来源，更新不跟随上游默认分支。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sha2::{Digest, Sha256};
use winc_backend::fs;
use winc_config::{Json, RegistrySource, RegistryStatus, plugin};
use winc_editor::format::Cancel;
use winc_i18n::{Locale, t};
use winc_preview::zip::Archive;

use super::community::{CommunityError, github};
use super::install::{self, InstallPlugin, invalid, io_problem};
use super::sources::plugin_dir_name;
use crate::web::Failure;

/// Winc 官方主服务提供的插件索引（支持 gzip 压缩与 `ETag` 缓存）；不可用时自动回退到 GitHub。
const PRIMARY_INDEX_URL: &str = "https://api.winc.si/plugins/v1/index.json";
const PRIMARY_INDEX_TIMEOUT: u64 = 8;
const INDEX_URL: &str = "https://raw.githubusercontent.com/DEEIX-AI/winc-registry/main/index.json";
const INDEX_API_URL: &str =
    "https://api.github.com/repos/DEEIX-AI/winc-registry/contents/index.json?ref=main";
const MAX_INDEX: usize = 16 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;

/// 一个经过来源校验的插件。多个插件可以同仓库、同提交。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub(super) id: String,
    pub(super) version: String,
    pub(super) repository: String,
    pub(super) path: String,
    pub(super) commit: String,
    pub(super) date: String,
    pub(super) official: bool,
    /// 是否为代码插件，市场中只有官方插件可以是代码插件。
    code: bool,
    pub(super) digest: String,
    pub(super) status: RegistryStatus,
    identity: (u64, u64),
    revoked: BTreeSet<String>,
    names: BTreeMap<String, String>,
    descriptions: BTreeMap<String, String>,
    pub(super) categories: Vec<plugin::Category>,
}

/// 把仓库全名 `full_name`（`owner/name`）拆成所有者和仓库名。
///
/// 名称不是由字母、数字、`-`、`_`、`.` 组成的两段，或某段为 `.`、`..` 时返回 `None`。
fn repo_parts(full_name: &str) -> Option<(&str, &str)> {
    let (owner, name) = full_name.split_once('/')?;
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && (part.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (valid(owner) && valid(name)).then_some((owner, name))
}

pub(super) fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

use super::code::messages::is_bidi_control;

pub(super) fn sanitize_plain_text(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(max_chars * 4));
    let mut pending_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t' | ' ') {
            if !cleaned.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_control() || is_bidi_control(ch) {
            continue;
        }
        if pending_space {
            cleaned.push(' ');
            pending_space = false;
        }
        cleaned.push(ch);
    }
    if let Some((end, _)) = cleaned.char_indices().nth(max_chars) {
        cleaned.truncate(cleaned[..end].trim_end().len());
        cleaned.push('…');
    }
    cleaned
}

fn translations(item: &Json, key: &str, limit: usize) -> Option<BTreeMap<String, String>> {
    item.get(key)?
        .as_object()?
        .iter()
        .map(|(tag, text)| Some((tag.clone(), sanitize_plain_text(text.as_str()?, limit))))
        .collect()
}

/// 读取作者声明的分类，忽略当前版本不认识的分类。
fn categories(item: &Json) -> Vec<plugin::Category> {
    let named = item.get("categories").and_then(Json::as_array);
    let mut found: Vec<_> = (named.into_iter().flatten())
        .filter_map(|name| plugin::Category::from_key(name.as_str()?))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

fn localized(values: &BTreeMap<String, String>, locale: Locale) -> Option<&str> {
    plugin::fallback_tags(values.keys().map(String::as_str), locale)
        .into_iter()
        .find_map(|key| values.get(key))
        .or_else(|| values.values().next())
        .map(String::as_str)
        .filter(|text| !text.is_empty())
}

impl Entry {
    /// 在架与撤回条目共用来源和归档校验，撤回条目不要求展示信息。
    fn parse(item: &Json, withdrawn: bool) -> Option<Self> {
        let source = item.get("source")?;
        let download = item.get("download")?;
        let id = item.get("id")?.as_str()?;
        let version = item.get("version")?.as_str()?;
        let repository = source
            .get("url")?
            .as_str()?
            .strip_prefix("https://github.com/")?;
        repo_parts(repository)?;
        let commit = source.get("commit")?.as_str()?;
        let path = source.get("path")?.as_str()?;
        let official = source.get("official")?.as_bool()?;
        let digest = download.get("filesSha256")?.as_str()?;
        if !plugin::valid_id(id)
            || !plugin::valid_version(version)
            || !plugin_dir_name(path.strip_prefix("plugins/")?)
            || !hex(commit, 40)
            || !hex(digest, 64)
            || official != repository.eq_ignore_ascii_case("DEEIX-AI/winc-plugins")
            || download.get("type")?.as_str()? != "github-archive"
            || download.get("url")?.as_str()? != archive_url(repository, commit)
        {
            return None;
        }
        let number = |name| {
            source
                .get(name)?
                .as_str()?
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
        };
        let identity = (number("ownerId")?, number("repositoryId")?);
        let status = match (withdrawn, item.get("status")?.as_str()?) {
            (true, "unlisted") => RegistryStatus::Unlisted,
            (true, "blocked") => RegistryStatus::Blocked,
            (false, "active") => RegistryStatus::Active,
            (false, "deprecated") => RegistryStatus::Deprecated(match item.get("replacement") {
                None => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .filter(|other| *other != id && plugin::valid_id(other))?
                        .to_owned(),
                ),
            }),
            _ => return None,
        };
        let revoked = revoked(item)?;
        let (date, names, descriptions) = if withdrawn {
            Default::default()
        } else {
            if !id.contains('.')
                || !id.split('.').all(plugin::valid_local_id)
                || official != id.starts_with("winc.")
                || revoked.contains(commit)
            {
                return None;
            }
            let date = source.get("committedAt")?.as_str()?.get(..10)?;
            (
                sanitize_plain_text(date, 10),
                translations(item, "names", 120)?,
                translations(item, "descriptions", 160)?,
            )
        };
        Some(Self {
            status,
            identity,
            revoked,
            id: id.into(),
            version: version.into(),
            repository: repository.into(),
            path: path.into(),
            commit: commit.into(),
            official,
            code: item.get("kind").and_then(Json::as_str) == Some("code"),
            digest: digest.into(),
            date,
            names,
            descriptions,
            categories: categories(item),
        })
    }

    pub(super) fn name(&self, locale: Locale) -> &str {
        localized(&self.names, locale).unwrap_or(&self.id)
    }

    pub(super) fn description(&self, locale: Locale) -> &str {
        localized(&self.descriptions, locale).unwrap_or_default()
    }

    pub(super) fn matches_source(&self, source: &winc_config::PluginSource) -> bool {
        // 身份发生变化时仍允许查看新版，替换必须确认并重新授权。旧记录仅匹配原地址。
        source
            .registry
            .as_ref()
            .is_some_and(|record| record.identity.is_some() || source.same_repository(&self.url()))
    }

    pub(super) fn newer_than(&self, version: &str, source: &winc_config::PluginSource) -> bool {
        if self.commit == source.commit {
            return false;
        }
        match winc_config::compare_versions(&self.version, version) {
            std::cmp::Ordering::Greater => true,
            // 同版本仅允许原仓库内迁移目录；换人或换仓库必须升版。
            std::cmp::Ordering::Equal => {
                self.version == version
                    && self.same_identity(source)
                    && source.path.as_deref() != Some(self.path.as_str())
            }
            std::cmp::Ordering::Less => false,
        }
    }

    fn same_identity(&self, source: &winc_config::PluginSource) -> bool {
        source.registry.as_ref().and_then(|record| record.identity) == Some(self.identity)
    }

    /// 固定提交和版本未变时，仓库改名或等内容目录迁移只需同步来源。
    pub(super) fn sync_location(&self, version: &str, source: &mut winc_config::PluginSource) {
        if self.same_identity(source) && self.commit == source.commit && self.version == version {
            source.url = self.url();
            source.path = Some(self.path.clone());
        }
    }

    /// 等待用户确认时再次核对已下载版本的来源，不能跨维护者沿用确认。
    pub(super) fn confirms(&self, version: &str, source: &winc_config::PluginSource) -> bool {
        self.version == version
            && self.same_identity(source)
            && self.commit == source.commit
            && source.path.as_deref() == Some(self.path.as_str())
            && Some(&self.status) == source.registry_status()
    }

    pub(super) fn url(&self) -> String {
        format!("https://github.com/{}", self.repository)
    }
}

fn archive_url(repository: &str, commit: &str) -> String {
    format!("https://codeload.github.com/{repository}/zip/{commit}")
}

fn invalid_index() -> CommunityError {
    CommunityError::Other(Failure::Invalid.message())
}

fn revoked(item: &Json) -> Option<BTreeSet<String>> {
    let Some(list) = item.get("blockedCommits") else {
        return Some(BTreeSet::new());
    };
    let commits = list
        .as_array()?
        .iter()
        .map(|value| value.as_str().filter(|s| hex(s, 40)).map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    if commits.windows(2).any(|pair| pair[0] >= pair[1]) {
        return None;
    }
    Some(commits.into_iter().collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// Registry 统一生成的 UTC 时间，避免并发请求晚到的旧索引覆盖新状态。
    pub(super) published_at: Option<String>,
    pub(super) entries: Vec<Entry>,
    positions: BTreeMap<String, usize>,
    withdrawn: BTreeMap<String, (RegistryStatus, BTreeSet<String>)>,
}

impl Index {
    pub(super) fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.get(*self.positions.get(id)?)
    }

    pub(super) fn installed_status(&self, id: &str, commit: &str) -> RegistryStatus {
        let (status, revoked) = if let Some(entry) = self.entry(id) {
            (&entry.status, &entry.revoked)
        } else if let Some((status, revoked)) = self.withdrawn.get(id) {
            (status, revoked)
        } else {
            return RegistryStatus::Unlisted;
        };
        if revoked.contains(commit) {
            RegistryStatus::Blocked
        } else {
            status.clone()
        }
    }
}

pub(super) fn notice(status: &RegistryStatus) -> Option<String> {
    match status {
        RegistryStatus::Blocked => Some(t!("settings-plugin-blocked").to_owned()),
        RegistryStatus::Unlisted => Some(t!("settings-plugin-unlisted").to_owned()),
        RegistryStatus::Deprecated(Some(id)) => {
            Some(t!("settings-plugin-replacement", id = id.as_str()))
        }
        RegistryStatus::Deprecated(None) => Some(t!("settings-plugin-deprecated").to_owned()),
        RegistryStatus::Active => None,
    }
}

pub(super) fn parse_index(body: &[u8]) -> Result<Index, CommunityError> {
    if body.len() > MAX_INDEX {
        return Err(invalid_index());
    }
    let root = std::str::from_utf8(body)
        .ok()
        .and_then(Json::parse)
        .ok_or_else(invalid_index)?;
    if root.get("schemaVersion").and_then(Json::as_number) != Some(1.0) {
        return Err(invalid_index());
    }
    let items = root
        .get("plugins")
        .and_then(Json::as_array)
        .ok_or_else(invalid_index)?;
    let mut positions = BTreeMap::new();
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        if !matches!(
            item.get("kind").and_then(Json::as_str),
            Some("code" | "declarative")
        ) {
            return Err(invalid_index());
        }
        let entry = Entry::parse(item, false).ok_or_else(invalid_index)?;
        if entry.code && !entry.official {
            continue;
        }
        if positions.insert(entry.id.clone(), entries.len()).is_some() {
            return Err(invalid_index());
        }
        entries.push(entry);
    }
    for entry in &entries {
        if let RegistryStatus::Deprecated(Some(replacement)) = &entry.status
            && positions
                .get(replacement)
                .is_none_or(|&i| entries[i].status != RegistryStatus::Active)
        {
            return Err(invalid_index());
        }
    }
    let mut withdrawn = BTreeMap::new();
    if let Some(items) = root.get("withdrawn") {
        for item in items.as_array().ok_or_else(invalid_index)? {
            let entry = Entry::parse(item, true).ok_or_else(invalid_index)?;
            if positions.contains_key(&entry.id)
                || withdrawn
                    .insert(entry.id, (entry.status, entry.revoked))
                    .is_some()
            {
                return Err(invalid_index());
            }
        }
    }
    let published_at = root
        .get("publishedAt")
        .and_then(Json::as_str)
        .map(str::to_owned);
    Ok(Index {
        published_at,
        entries,
        positions,
        withdrawn,
    })
}

/// 只读取 Winc 官方索引：优先从 `api.winc.si` 获取，不可达或响应校验未通过时回退到 GitHub
/// 原始文件与 GitHub 接口。
pub(super) fn fetch() -> Result<Index, CommunityError> {
    fetch_with(
        || crate::web::fetch_compressed(PRIMARY_INDEX_URL, PRIMARY_INDEX_TIMEOUT, MAX_INDEX as u64),
        || {
            github::raw_get(INDEX_URL, INDEX_API_URL, 15, MAX_INDEX as u64, &mut false)
                .map_err(CommunityError::from)
        },
    )
}

/// 优先拉取并校验主索引源，任一环节失败时静默回退到备用源。
fn fetch_with(
    primary: impl FnOnce() -> Result<Vec<u8>, Failure>,
    fallback: impl FnOnce() -> Result<Vec<u8>, CommunityError>,
) -> Result<Index, CommunityError> {
    if let Ok(body) = primary()
        && let Ok(index) = parse_index(&body)
    {
        return Ok(index);
    }
    let body = fallback()?;
    parse_index(&body)
}

pub(super) fn download(entry: &Entry) -> Result<Vec<u8>, String> {
    crate::web::fetch(
        &archive_url(&entry.repository, &entry.commit),
        90,
        Some(MAX_ARCHIVE),
    )
    .map_err(|err| err.message())
}

/// 只写入选定目录。按 Registry 的规范 JSON 编码计算完整文件集合的摘要，含末尾换行。
fn extract(
    entry: &Entry,
    archive: &Archive<'_>,
    into: &Path,
    cancel: &Cancel,
) -> Result<(), String> {
    let (_, repo) = repo_parts(&entry.repository).ok_or_else(invalid)?;
    let prefix = format!("{repo}-{}/{}/", entry.commit, entry.path);
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for (index, path) in archive.names().enumerate() {
        if cancel.is_cancelled() {
            return Err(invalid());
        }
        let Some(name) = path
            .strip_prefix(&prefix)
            // GitHub ZIP archives include the selected plugin directory itself.
            // Its exact prefix leaves an empty relative name and is not a file.
            .filter(|name| !name.is_empty() && !name.ends_with('/'))
        else {
            continue;
        };
        let relative = plugin::relative_path(name).ok_or_else(invalid)?;
        let size = archive.regular_size(index).ok_or_else(invalid)?;
        if size > 64 * 1024 * 1024
            || total + size > MAX_ARCHIVE as usize
            || files.len() >= 10000
            || !seen.insert(name.to_lowercase())
            || name
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
        {
            return Err(invalid());
        }
        let data = archive
            .read_at(index)
            .ok_or_else(invalid)?
            .map_err(|_| invalid())?;
        if data.len() != size {
            return Err(invalid());
        }
        total += size;
        files.insert(
            name.to_owned(),
            Json::String(format!("{:x}", Sha256::digest(&data))),
        );
        let dest = into.join(relative);
        fs::create_dir_all(dest.parent().ok_or_else(invalid)?).map_err(io_problem)?;
        fs::create_new(&dest, &data).map_err(io_problem)?;
        if archive.is_executable(index) {
            install::make_executable(&dest).map_err(io_problem)?;
        }
    }
    let mut map = Json::Object(files).write(0);
    map.push('\n');
    if format!("{:x}", Sha256::digest(map.as_bytes())) != entry.digest {
        return Err(t!("settings-plugin-registry-mismatch").to_owned());
    }
    Ok(())
}

pub(super) fn prepare(
    entry: &Entry,
    root: &Path,
    bytes: &[u8],
    cancel: &Cancel,
) -> Result<InstallPlugin, String> {
    let temp = install::create_temp_dir(root)?;
    let dir = temp.path().join("plugin");
    let archive = Archive::open(bytes).map_err(|_| invalid())?;
    extract(entry, &archive, &dir, cancel)?;
    let text = super::manifest_text(&dir.join("plugin.json"))?;
    let (manifest, _) = Json::parse_jsonc(&text).ok_or_else(invalid)?;
    let kind = if entry.code { "code" } else { "declarative" };
    if manifest.get("manifestVersion").and_then(Json::as_number) != Some(1.0)
        || manifest.get("type").and_then(Json::as_str) != Some(kind)
        || manifest.get("main").is_some() != entry.code
    {
        return Err(invalid());
    }
    let mut prepared = install::prepare_from_git(
        dir,
        root,
        &entry.url(),
        &entry.commit,
        Some(entry.path.clone()),
        &[],
        &temp,
    )?;
    if prepared.id != entry.id || prepared.version != entry.version {
        return Err(invalid());
    }
    prepared.archive_sha256 = Some(format!("{:x}", Sha256::digest(bytes)));
    prepared.git_source.as_mut().ok_or_else(invalid)?.registry = Some(Box::new(RegistrySource {
        identity: Some(entry.identity),
        status: entry.status.clone(),
    }));
    Ok(prepared)
}

/// 两个插件来自同一提交。首项摘要按 Registry 的文件清单编码计算。
#[cfg(test)]
pub(crate) const SAMPLE: &str = r#"{
  "schemaVersion": 1,
  "plugins": [
    {
      "id": "acme.zig",
      "kind": "declarative", "status": "active",
      "version": "1.0.0",
      "names": {"en-US": "Zig Tools"},
      "descriptions": {"en-US": "Zig tools for Winc", "zh-CN": "Zig 工具"},
      "source": {"ownerId":"31","repositoryId":"72","url": "https://github.com/acme/winc-zig", "path": "plugins/zig", "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "committedAt": "2026-11-20T09:15:00Z", "official": false},
      "download": {"type": "github-archive", "url": "https://codeload.github.com/acme/winc-zig/zip/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "filesSha256": "7715e058eb4bfaa1f0608ae194db950e3ac3a33ae47570e4d13ca16bff012a8f"}
    },
    {
      "id": "nord.nord",
      "kind": "declarative", "status": "active",
      "version": "1.0.0",
      "names": {"en-US": "Nord"},
      "descriptions": {"en-US": "Arctic color palette and syntax theme."},
      "source": {"ownerId":"31","repositoryId":"72","url": "https://github.com/acme/winc-zig", "path": "plugins/nord", "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "committedAt": "2026-10-05T09:15:00Z", "official": false},
      "download": {"type": "github-archive", "url": "https://codeload.github.com/acme/winc-zig/zip/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "filesSha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }
  ]
}"#;

#[cfg(test)]
mod tests;
