//! 读取插件 `locales/` 目录中的翻译表并按界面语言解析清单文本。

use std::path::{Path, PathBuf};

use winc_backend::fs;
use winc_config::plugin::{
    LocaleTables, MAX_LOCALE_BYTES, MAX_LOCALE_FILES, Plugin, locale_tag_from_file_name,
    parse_locale_table,
};
use winc_i18n::{Locale, t};
use winc_preview::zip::Archive;

/// 读取单个语言文件时发现的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LocaleFileProblem {
    /// 文件是符号链接、越界、无法读取、不是有效 JSONC 或结构不合法。
    Invalid(String),
    /// 文件大小超过 [`MAX_LOCALE_BYTES`]。
    TooLarge(String),
}

impl LocaleFileProblem {
    fn message(&self) -> String {
        match self {
            Self::Invalid(file) => t!("config-plugin-locale-invalid", file = file.as_str()),
            Self::TooLarge(file) => t!(
                "config-plugin-locale-size",
                file = file.as_str(),
                limit = MAX_LOCALE_BYTES
            ),
        }
    }
}

/// 从插件目录读取到的全部语言表与文件级问题。
#[derive(Debug, Default)]
pub(super) struct LoadedLocales {
    tables: LocaleTables,
    problems: Vec<LocaleFileProblem>,
}

impl LoadedLocales {
    /// 返回读出的翻译表。
    pub(super) fn tables(&self) -> &LocaleTables {
        &self.tables
    }

    /// 返回每个被忽略的文件或目录（相对于插件目录）及其说明。
    pub(super) fn problems(&self) -> impl Iterator<Item = (&str, String)> {
        self.problems.iter().map(|problem| match problem {
            LocaleFileProblem::Invalid(file) | LocaleFileProblem::TooLarge(file) => {
                (file.as_str(), problem.message())
            }
        })
    }
}

/// 读取插件目录下的 `locales/*.json`，超出大小或格式不合法的文件忽略并记入问题列表。
pub(super) fn load_locales(folder: &Path) -> LoadedLocales {
    let mut loaded = LoadedLocales::default();
    let dir = folder.join("locales");
    let metadata = match fs::symlink_metadata(&dir) {
        Ok(metadata) => metadata,
        Err(error) if fs::is_absent(&error) => return loaded,
        Err(_) => {
            loaded
                .problems
                .push(LocaleFileProblem::Invalid("locales".to_owned()));
            return loaded;
        }
    };
    if metadata.is_symlink() {
        loaded
            .problems
            .push(LocaleFileProblem::Invalid("locales".to_owned()));
        return loaded;
    }
    if !metadata.is_dir() {
        return loaded;
    }
    let Ok(root) = winc_config::files::canonicalize(folder) else {
        loaded
            .problems
            .push(LocaleFileProblem::Invalid("locales".to_owned()));
        return loaded;
    };
    if !winc_config::files::canonicalize(&dir).is_ok_and(|path| path.starts_with(&root)) {
        loaded
            .problems
            .push(LocaleFileProblem::Invalid("locales".to_owned()));
        return loaded;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        loaded
            .problems
            .push(LocaleFileProblem::Invalid("locales".to_owned()));
        return loaded;
    };

    let mut candidates: Vec<(String, String, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        if entry.kind.is_dir() {
            continue;
        }
        let Some(name) = entry.name.to_str() else {
            continue;
        };
        let Some(tag) = locale_tag_from_file_name(name) else {
            continue;
        };
        candidates.push((name.to_owned(), tag, entry.path()));
    }
    sort_and_limit(&mut candidates, |entry| (&entry.1, &entry.0));

    for (name, tag, path) in candidates {
        let rel = format!("locales/{name}");
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        }
        let Ok(real) = winc_config::files::canonicalize(&path) else {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        };
        if !real.starts_with(&root) {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        }
        let Ok((bytes, _)) = fs::read_range(&real, 0, (MAX_LOCALE_BYTES + 1) as u32) else {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        };
        if bytes.len() > MAX_LOCALE_BYTES {
            loaded.problems.push(LocaleFileProblem::TooLarge(rel));
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        };
        let Some(table) = parse_locale_table(&text) else {
            loaded.problems.push(LocaleFileProblem::Invalid(rel));
            continue;
        };
        loaded.tables.insert(&tag, table);
    }
    loaded
}

/// 从压缩包中读取 `locales/*.json`，供安装前的替换确认获取本地化名称。
pub(super) fn load_locales_from_zip(zip: &Archive<'_>, prefix: &str) -> LocaleTables {
    let mut candidates: Vec<(String, String, usize)> = Vec::new();
    for (index, name) in zip.names().enumerate() {
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let Some(file) = rest.strip_prefix("locales/") else {
            continue;
        };
        if file.contains('/') {
            continue;
        }
        let Some(tag) = locale_tag_from_file_name(file) else {
            continue;
        };
        candidates.push((file.to_owned(), tag, index));
    }
    sort_and_limit(&mut candidates, |entry| (&entry.1, &entry.0));

    let mut tables = LocaleTables::default();
    for (_, tag, index) in candidates {
        let Some(Ok(bytes)) = zip.read_at(index) else {
            continue;
        };
        if bytes.len() > MAX_LOCALE_BYTES {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        if let Some(table) = parse_locale_table(text) {
            tables.insert(&tag, table);
        }
    }
    tables
}

/// 按 `locale` 和已读取的翻译表解析清单副本，并附上语言文件问题。
pub(super) fn resolve(raw: &Plugin, loaded: &LoadedLocales, locale: Locale) -> Plugin {
    let mut plugin = raw.clone();
    for problem in &loaded.problems {
        plugin.problems.push(problem.message());
    }
    plugin.apply_locales(&loaded.tables, locale);
    plugin
}

/// 语言文件超过上限时按标签与界面语言的相关程度取前若干个，否则按文件名排序。
pub(super) fn sort_and_limit<T>(entries: &mut Vec<T>, key: impl Fn(&T) -> (&str, &str)) {
    if entries.len() > MAX_LOCALE_FILES {
        entries.sort_by(|a, b| {
            let (ta, na) = key(a);
            let (tb, nb) = key(b);
            (tag_priority(ta), na).cmp(&(tag_priority(tb), nb))
        });
        entries.truncate(MAX_LOCALE_FILES);
    } else {
        entries.sort_by(|a, b| key(a).1.cmp(key(b).1));
    }
}

fn tag_priority(tag: &str) -> u8 {
    let language = tag.split('-').next().unwrap_or(tag);
    if Locale::ALL.iter().any(|locale| locale.tag() == tag) {
        0
    } else if Locale::ALL
        .iter()
        .any(|locale| locale.tag().split('-').next() == Some(tag))
    {
        1
    } else if Locale::ALL
        .iter()
        .any(|locale| locale.tag().split('-').next() == Some(language))
    {
        2
    } else {
        3
    }
}
