//! `main.binaries`：按系统与架构声明的预编译程序压缩包。

use crate::Json;

use super::super::issue::{Expected, Issue, Reason, quoted, text_field, unknown_keys};
use super::super::keys::{BINARY_FIELDS, BINARY_TARGETS};
use super::super::{Platform, Platforms};

/// 单个下载地址的最大字节数。
const MAX_BINARY_URL_BYTES: usize = 2048;

/// 单个压缩包的最大字节数。
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;

/// 预编译程序适用的处理器架构。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    /// 64 位 ARM。
    Arm64,
    /// 64 位 x86。
    X64,
}

impl Arch {
    /// 本机的处理器架构，不是受支持的架构时为 `None`。
    pub fn local() -> Option<Self> {
        match std::env::consts::ARCH {
            "aarch64" => Some(Self::Arm64),
            "x86_64" => Some(Self::X64),
            _ => None,
        }
    }

    /// 返回清单键与界面中使用的架构名称。
    pub fn key(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X64 => "x64",
        }
    }
}

/// 一个预编译程序压缩包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    /// 下载地址，以 `https://` 开头。
    pub url: String,
    /// 压缩包内容的 SHA-256，64 位小写十六进制。
    pub sha256: String,
    /// 压缩包的字节数。
    pub size: u64,
}

/// 清单声明的一项预编译程序。
pub type BinaryEntry = (Platform, Arch, Binary);

/// 读取 `main.binaries`，没有时为空。键对应的系统须在 `platforms` 之中。
pub(super) fn read(
    item: &Json,
    platforms: Platforms,
    notes: &mut Vec<Issue>,
) -> Result<Vec<BinaryEntry>, Issue> {
    let Some(value) = item.get("binaries") else {
        return Ok(Vec::new());
    };
    let map = (value.as_object()).ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
    if map.is_empty() {
        return Err(Reason::Empty.into());
    }
    let mut found = Vec::new();
    for (key, entry) in map {
        let Some((platform, arch)) = target(key) else {
            let reason = Reason::NotOneOf(quoted(key), BINARY_TARGETS);
            return Err(Issue::from(reason).at(key).on_key());
        };
        if !platforms.contains(platform) {
            let reason = Reason::UndeclaredPlatform(platform.key().into());
            return Err(Issue::from(reason).at(key).on_key());
        }
        let binary = read_binary(entry, notes, key).map_err(|issue| issue.at(key))?;
        found.push((platform, arch, binary));
    }
    Ok(found)
}

/// 把 `<系统>-<架构>` 形式的键拆成系统与架构。
fn target(key: &str) -> Option<(Platform, Arch)> {
    if !BINARY_TARGETS.contains(&key) {
        return None;
    }
    let (os, arch) = key.split_once('-')?;
    let platform = Platforms::ALL
        .iter()
        .find(|platform| platform.key() == os)?;
    let arch = [Arch::Arm64, Arch::X64]
        .into_iter()
        .find(|each| each.key() == arch)?;
    Some((platform, arch))
}

fn read_binary(item: &Json, notes: &mut Vec<Issue>, key: &str) -> Result<Binary, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    notes.extend(
        unknown_keys(item, BINARY_FIELDS)
            .into_iter()
            .map(|issue| issue.at(key).at("binaries")),
    );
    let url = text_field(item, "url")?;
    if url.len() > MAX_BINARY_URL_BYTES {
        return Err(Issue::from(Reason::TooLong(MAX_BINARY_URL_BYTES)).at("url"));
    }
    if !super::super::git::valid_binary_url(&url) {
        return Err(Issue::from(Reason::BadBinaryUrl(url)).at("url"));
    }
    let sha256 = text_field(item, "sha256")?;
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Issue::from(Reason::BadSha256(sha256)).at("sha256"));
    }
    let size = size_field(item)?;
    Ok(Binary { url, sha256, size })
}

/// 读取 `size`：1 至 [`MAX_BINARY_BYTES`] 之间的整数。
fn size_field(item: &Json) -> Result<u64, Issue> {
    let value = item
        .get("size")
        .ok_or_else(|| Issue::from(Reason::Missing("size")))?;
    let at = |reason: Reason| Issue::from(reason).at("size");
    let number = (value.as_number()).ok_or_else(|| at(Reason::Type(Expected::Number)))?;
    if number.fract() != 0.0 {
        return Err(at(Reason::NotInteger(value.compact())));
    }
    if number < 1.0 || number > MAX_BINARY_BYTES as f64 {
        return Err(at(Reason::Range(1, MAX_BINARY_BYTES as usize)));
    }
    Ok(number as u64)
}
