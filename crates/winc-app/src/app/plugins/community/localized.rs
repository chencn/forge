//! 社区插件列表中按界面语言显示的插件名称与简介。
//!
//! 每个仓库最多一次接口请求（目录树），其余文件都经 `raw.githubusercontent.com` 取回。只含
//! 一个插件的仓库读取它的 `plugin.json`，名称或简介是 `%键%` 引用时再按界面语言的回退顺序
//! 取回需要的语言文件。已取回的目录树、清单和语言文件按仓库缓存，仓库的推送时间不变时不再
//! 请求。任何一步失败都让仓库保持可见并使用仓库简介。目录树读取成功而其中没有插件的仓库从
//! 列表中去掉。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use winc_config::plugin::{
    LocaleTable, LocaleTables, MAX_LOCALE_BYTES, Plugin, fallback_tags, locale_reference,
    parse_locale_table,
};
use winc_i18n::Locale;

use super::overview::{OverviewSlot, raw_url, read_tree};
use super::*;
use crate::app::plugins::MAX_MANIFEST_BYTES;

/// 同时处理的仓库数。
const WORKERS: usize = 4;

/// 单仓库推送时间标识的最大字符数。
const MAX_STAMP_CHARS: usize = 40;

/// 列表中一个仓库对应的插件名称与简介，只含界面语言下可以直接显示的部分。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Localized {
    /// 插件名称，名称仍是引用、为空或无法解析时为 `None`。
    pub name: Option<String>,
    /// 插件简介，简介仍是引用、为空或无法解析时为 `None`。
    pub description: Option<String>,
}

/// 一个仓库已取回的内容。
#[derive(Debug, Clone, Default)]
struct Cached {
    /// 取回目录树时仓库的推送时间标识。
    stamp: String,
    /// 目录树中的插件。
    slots: Vec<OverviewSlot>,
    /// 唯一插件的清单原文。
    manifest: Option<String>,
    /// 已取回并解析的语言表，按语言标签索引，无法解析的文件记为空表。
    tables: BTreeMap<String, LocaleTable>,
}

/// 按仓库全名索引的缓存。
static CACHE: Mutex<BTreeMap<String, Cached>> = Mutex::new(BTreeMap::new());

fn cache() -> std::sync::MutexGuard<'static, BTreeMap<String, Cached>> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 返回 `stamp` 作为缓存键可以使用的形式：不超过 [`MAX_STAMP_CHARS`] 个字符且只含数字、字母
/// 与 `:+.-`，否则为空。
pub(super) fn clean_stamp(stamp: &str) -> String {
    let fits = stamp.len() <= MAX_STAMP_CHARS
        && (stamp.bytes())
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'+' | b'.' | b'-'));
    if fits {
        stamp.to_owned()
    } else {
        String::new()
    }
}

/// 清单文字 `manifest` 的名称或简介是否引用了语言文件中的键。清单无法解析时为 `false`。
fn references_locale(manifest: &str) -> bool {
    Plugin::parse(manifest, winc_version::VERSION).is_ok_and(|plugin| {
        locale_reference(&plugin.name).is_some() || locale_reference(&plugin.description).is_some()
    })
}

/// 按界面语言 `locale` 和语言表 `tables` 解析清单 `manifest` 中的名称与简介。
///
/// 解析后仍是引用或为空的部分为 `None`，其余用 [`sanitize_plain_text`] 清理并截断。清单无法
/// 解析时返回 `None`。
pub(super) fn localize(manifest: &str, tables: &LocaleTables, locale: Locale) -> Option<Localized> {
    let mut plugin = Plugin::parse(manifest, winc_version::VERSION).ok()?;
    plugin.apply_locales(tables, locale);
    let clean = |text: &str, limit: usize| {
        let cleaned = sanitize_plain_text(text, limit);
        (locale_reference(text).is_none() && !cleaned.is_empty()).then_some(cleaned)
    };
    Some(Localized {
        name: clean(&plugin.name, MAX_NAME_CHARS),
        description: clean(&plugin.description, MAX_DESCRIPTION_CHARS),
    })
}

/// 把已取回的内容 `entry` 并入仓库 `name` 的缓存。推送时间标识为空时不缓存。
fn store(name: &str, entry: Cached) {
    if entry.stamp.is_empty() {
        return;
    }
    let mut cache = cache();
    match cache.get_mut(name) {
        Some(known) if known.stamp == entry.stamp => {
            known.manifest = known.manifest.take().or(entry.manifest);
            for (tag, table) in entry.tables {
                known.tables.entry(tag).or_insert(table);
            }
        }
        _ => {
            cache.insert(name.to_owned(), entry);
        }
    }
}

/// 仓库 `name` 在推送时间标识 `stamp` 下已缓存的内容，标识为空或不一致时为 `None`。
fn lookup(name: &str, stamp: &str) -> Option<Cached> {
    if stamp.is_empty() {
        return None;
    }
    cache()
        .get(name)
        .filter(|known| known.stamp == stamp)
        .cloned()
}

/// 从仓库 `full_name` 取回文件 `path`，不超过 `limit` 字节且是有效的 UTF-8。
fn fetch_text(full_name: &str, path: &str, limit: u64) -> Option<String> {
    let url = raw_url(full_name, path)?;
    let body = super::github::raw_get(&url, FETCH_TIMEOUT, limit).ok()?;
    String::from_utf8(body).ok()
}

/// 解析唯一的插件 `slot` 在界面语言 `locale` 下的名称与简介，补全 `entry` 中缺少的清单与
/// 语言表。取回失败时返回 `None`，已取回的部分保留在 `entry` 中。
fn resolve_slot(
    full_name: &str,
    slot: &OverviewSlot,
    entry: &mut Cached,
    locale: Locale,
) -> Option<Localized> {
    if entry.manifest.is_none() {
        let path = slot.manifest_path();
        entry.manifest = Some(fetch_text(full_name, &path, MAX_MANIFEST_BYTES as u64)?);
    }
    let manifest = entry.manifest.clone()?;
    let mut tables = LocaleTables::default();
    if references_locale(&manifest) {
        let tags = slot.locales.iter().map(|(tag, _)| tag.as_str());
        for tag in fallback_tags(tags, locale) {
            if !entry.tables.contains_key(tag) {
                let path = slot.locales.iter().find(|(known, _)| known == tag)?;
                let text = fetch_text(full_name, &path.1, MAX_LOCALE_BYTES as u64)?;
                let table = parse_locale_table(&text).unwrap_or_default();
                entry.tables.insert(tag.to_owned(), table);
            }
            tables.insert(tag, entry.tables.get(tag)?.clone());
        }
    }
    localize(&manifest, &tables, locale)
}

/// 单个仓库的处理结果。
enum Found {
    /// 目录树读取成功而其中没有插件。
    NoPlugin,
    /// 仓库保留在列表中，附带解析出的名称与简介。
    Listed(Option<Localized>),
}

/// 处理单个仓库 `item`，返回它是否保留以及它的名称与简介。
///
/// `no_tree` 为真时不请求目录树。目录树请求因频率限制或离线失败后设置 `no_tree`，其余仓库不再
/// 请求目录树。
fn resolve(item: &CommunityPlugin, locale: Locale, no_tree: &AtomicBool) -> Found {
    let mut entry = match lookup(&item.full_name, &item.pushed_stamp) {
        Some(entry) => entry,
        None if no_tree.load(Ordering::Relaxed) => return Found::Listed(None),
        None => {
            let slots = match read_tree(&item.full_name) {
                Ok(slots) => slots,
                Err(CommunityError::RateLimited { .. } | CommunityError::Offline) => {
                    no_tree.store(true, Ordering::Relaxed);
                    return Found::Listed(None);
                }
                Err(CommunityError::Other(_)) => return Found::Listed(None),
            };
            let entry = Cached {
                stamp: item.pushed_stamp.clone(),
                slots,
                ..Cached::default()
            };
            store(&item.full_name, entry.clone());
            entry
        }
    };
    if entry.slots.is_empty() {
        return Found::NoPlugin;
    }
    let localized = match entry.slots.as_slice() {
        [slot] => {
            let slot = slot.clone();
            resolve_slot(&item.full_name, &slot, &mut entry, locale)
        }
        _ => None,
    };
    store(&item.full_name, entry);
    Found::Listed(localized.filter(|found| *found != Localized::default()))
}

/// 用最多 [`WORKERS`] 个线程对 `items` 逐项运行 `work`，结果与 `items` 顺序一致。
fn run_all<T: Send>(
    items: &[CommunityPlugin],
    work: impl Fn(&CommunityPlugin) -> T + Sync,
) -> Vec<Option<T>> {
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<T>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else {
                        break;
                    };
                    let value = work(item);
                    *results[at].lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
                }
            });
        }
    });
    results
        .into_iter()
        .map(|slot| slot.into_inner().unwrap_or_else(PoisonError::into_inner))
        .collect()
}

/// 为刚解析的搜索结果 `items` 补全按界面语言 `locale` 显示的名称与简介，并去掉目录树中没有
/// 插件的仓库。
///
/// 先清理缓存中不在 `items` 里的仓库。目录树请求因频率限制或离线失败后，其余仓库不再请求
/// 目录树，保持仓库简介并留在列表中。
pub(super) fn enrich(items: Vec<CommunityPlugin>, locale: Locale) -> Vec<CommunityPlugin> {
    cache().retain(|name, _| items.iter().any(|item| item.full_name == *name));
    let no_tree = AtomicBool::new(false);
    let found = run_all(&items, |item| resolve(item, locale, &no_tree));
    let mut listed = Vec::with_capacity(items.len());
    for (mut item, found) in items.into_iter().zip(found) {
        match found {
            Some(Found::NoPlugin) => {}
            Some(Found::Listed(localized)) => {
                item.localized = localized;
                listed.push(item);
            }
            None => listed.push(item),
        }
    }
    listed
}

/// 按新的界面语言 `locale` 重新解析 `items` 的名称与简介，只使用缓存的目录树，不发出接口
/// 请求。没有缓存的仓库使用仓库简介。列表中的仓库都保留。
pub(super) fn relocalize(mut items: Vec<CommunityPlugin>, locale: Locale) -> Vec<CommunityPlugin> {
    let no_tree = AtomicBool::new(true);
    let found = run_all(&items, |item| resolve(item, locale, &no_tree));
    for (item, found) in items.iter_mut().zip(found) {
        item.localized = match found {
            Some(Found::Listed(localized)) => localized,
            Some(Found::NoPlugin) | None => None,
        };
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言表只有名称而没有简介时，名称按界面语言显示，简介保持为空而不显示 `%键%` 原文，
    /// 列表因此回退到仓库简介。
    #[test]
    fn missing_translation_keeps_the_repository_description() {
        let manifest = r#"{
            "id": "acme.zig",
            "name": "%plugin.name%",
            "description": "%plugin.description%",
            "version": "1.0.0",
            "winc": ">=0.2.0"
        }"#;
        let mut tables = LocaleTables::default();
        let table = LocaleTable::from([("plugin.name".to_owned(), "Zig 工具".to_owned())]);
        assert!(tables.insert("zh-CN", table));
        let found = localize(manifest, &tables, Locale::ZhCn).unwrap();
        assert_eq!(found.name.as_deref(), Some("Zig 工具"));
        assert_eq!(found.description, None);
        let none = localize(manifest, &LocaleTables::default(), Locale::ZhCn).unwrap();
        assert_eq!(none, Localized::default());
    }
}
