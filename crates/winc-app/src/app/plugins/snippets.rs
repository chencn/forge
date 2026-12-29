//! 随清单读取代码片段，并为当前窗口索引可用的名称和前缀。
//!
//! 用户和项目的片段文件按片段名称覆盖插件片段，合并后的列表见 [`SnippetIndex::apply_user`]。

use std::collections::BTreeSet;

use winc_config::plugin::{KeybindingTarget, SnippetSpec, parse_snippets};
use winc_editor::snippet::Snippet;
use winc_syntax::Language;

use super::*;

#[derive(Debug, Clone)]
pub(super) struct SnippetBody(pub(super) Arc<Snippet>);

impl PartialEq for SnippetBody {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SnippetBody {}

/// 代码片段的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnippetOrigin {
    /// 插件目录中的片段文件。
    Plugin,
    /// 配置目录下 `snippets` 中的片段文件。
    User,
    /// 项目中 `.winc/snippets` 下的片段文件。
    Project,
}

/// 代码片段及其显示信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnippetEntry {
    /// 片段名称。
    pub(crate) name: String,
    /// 片段说明。
    pub(crate) description: String,
    /// 插件显示名，用户和项目片段为空。
    plugin: Arc<str>,
    origin: SnippetOrigin,
    /// 全部前缀的显示文本。
    pub(crate) prefix_label: String,
    /// 前缀与说明在选择器中共享的显示文本。
    pub(crate) picker_detail: String,
    prefixes: Vec<String>,
    /// 片段文件中正文的原文，各行以换行符连接。
    text: String,
    body: SnippetBody,
}

impl SnippetEntry {
    /// 返回已解析的片段正文。
    pub(in crate::app) fn body(&self) -> &Snippet {
        &self.body.0
    }

    /// 返回来源的显示文本：插件的显示名，或表示用户片段、项目片段的文字。
    pub(crate) fn source(&self) -> &str {
        match self.origin {
            SnippetOrigin::Plugin => &self.plugin,
            SnippetOrigin::User => t!("snippet-origin-user"),
            SnippetOrigin::Project => t!("snippet-origin-project"),
        }
    }

    /// 返回写入片段文件所需的定义。
    pub(super) fn spec(&self) -> SnippetSpec {
        SnippetSpec {
            name: self.name.clone(),
            prefixes: self.prefixes.clone(),
            body: self.text.clone(),
            description: self.description.clone(),
            scope: Vec::new(),
        }
    }
}

/// 一个用户片段文件中的条目：键为片段名称，值为条目及其 `scope`，`None` 表示隐藏同名片段。
pub(super) type OverrideFile = BTreeMap<String, Option<(Arc<SnippetEntry>, Vec<String>)>>;

/// 一处位置中的全部用户片段文件：键为文件名去掉 `.json` 后的语言标识。
pub(super) type OverrideLayer = BTreeMap<String, OverrideFile>;

/// 适用于所有语言的用户片段文件的名称，不含 `.json`。
pub(super) const ALL_LANGUAGES: &str = "all";

#[derive(Debug)]
struct CatalogEntry {
    snippet: Arc<SnippetEntry>,
    language: Arc<str>,
    scope: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct CatalogSnippets {
    entries: Vec<CatalogEntry>,
    /// 按快捷键条目和步骤的下标保存正文，独立片段的步骤下标为零。
    pub(super) inline: BTreeMap<(usize, usize), SnippetBody>,
}

impl CatalogSnippets {
    /// 返回各语言的片段数，按语言首次出现的顺序排列，`*` 表示所有语言。
    pub(super) fn by_language(&self) -> Vec<(&str, usize)> {
        let mut languages: Vec<(&str, usize)> = Vec::new();
        for entry in &self.entries {
            match languages.iter_mut().find(|(id, _)| **id == *entry.language) {
                Some((_, count)) => *count += 1,
                None => languages.push((&entry.language, 1)),
            }
        }
        languages
    }

    /// 片段文件中是否有名为 `name` 的片段。
    pub(super) fn contains(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.snippet.name == name)
    }

    pub(super) fn load(folder: &Path, plugin: &mut Plugin) -> Self {
        let mut out = Self::default();
        if !plugin.snippets.is_empty() {
            let root = winc_config::files::canonicalize(folder);
            let source = Arc::from(plugin.name.as_str());
            let mut files = BTreeMap::new();
            for spec in &plugin.snippets {
                let path = &spec.path;
                let entries = files.entry(path).or_insert_with(|| {
                    let read = |file| {
                        let root = root.as_ref().map_err(ToString::to_string)?;
                        read_plugin_source(root, file, |limit| {
                            t!("settings-plugin-snippet-size", limit = limit)
                        })
                    };
                    let missing = (root.as_ref().ok()).and_then(|root| missing_source(root, path));
                    if let Some(message) = missing {
                        plugin
                            .problems
                            .push(t!("settings-plugin-snippet-problem", problem = message));
                        return Vec::new();
                    }
                    let text = match read(path) {
                        Ok(text) => text,
                        Err(error) => {
                            plugin.problems.push(problem(path, 1, &error));
                            return Vec::new();
                        }
                    };
                    load_file(path, &text, &source, &mut plugin.problems)
                });
                let language = Arc::from(spec.language.as_str());
                out.entries
                    .extend(entries.iter().map(|(snippet, scope)| CatalogEntry {
                        snippet: Arc::clone(snippet),
                        language: Arc::clone(&language),
                        scope: scope.clone(),
                    }));
            }
        }
        for (index, binding) in plugin.keybindings.iter().enumerate() {
            let steps = match &binding.target {
                KeybindingTarget::Steps(steps) => steps.as_slice(),
                target => std::slice::from_ref(target),
            };
            for (i, step) in steps.iter().enumerate() {
                let KeybindingTarget::InlineSnippet(body) = step else {
                    continue;
                };
                if let Some(body) = Snippet::parse_checked(body) {
                    out.inline.insert((index, i), SnippetBody(Arc::new(body)));
                } else {
                    let mut key = binding.key.clone();
                    if matches!(binding.target, KeybindingTarget::Steps(_)) {
                        key.push_str(&format!(" steps[{}]", i + 1));
                    }
                    plugin
                        .problems
                        .push(t!("settings-plugin-invalid-inline-snippet", key = key));
                }
            }
        }
        out
    }
}

pub(super) fn problem(file: &Path, line: usize, detail: &str) -> String {
    t!(
        "settings-plugin-snippet-problem",
        problem = format!("{}:{line}: {detail}", file.display())
    )
}

fn load_file(
    path: &Path,
    text: &str,
    plugin: &Arc<str>,
    problems: &mut Vec<String>,
) -> Vec<(Arc<SnippetEntry>, Vec<String>)> {
    let items = match parse_snippets(text) {
        Ok(items) => items,
        Err(line) => {
            problems.push(problem(path, line, t!("settings-plugin-snippet-json")));
            return Vec::new();
        }
    };
    items
        .into_iter()
        .filter_map(|item| match item {
            Ok(item) => build_entry(path, item, plugin, SnippetOrigin::Plugin, problems),
            Err(name) => {
                problems.push(invalid_fields(path, &name));
                None
            }
        })
        .collect()
}

/// 返回片段文件 `path` 中名为 `name` 的条目字段无效的问题。
pub(super) fn invalid_fields(path: &Path, name: &str) -> String {
    let file = path.display().to_string();
    t!("settings-plugin-snippet-fields", file = file, name = name)
}

/// 由片段文件 `path` 中的一项生成条目和其 `scope`，正文无效时记下问题并返回 `None`。
pub(super) fn build_entry(
    path: &Path,
    item: SnippetSpec,
    plugin: &Arc<str>,
    origin: SnippetOrigin,
    problems: &mut Vec<String>,
) -> Option<(Arc<SnippetEntry>, Vec<String>)> {
    let Some(body) = Snippet::parse_checked(&item.body) else {
        let file = path.display().to_string();
        let name = item.name;
        problems.push(t!("settings-plugin-snippet-body", file = file, name = name));
        return None;
    };
    let prefix_label = item.prefixes.join(", ");
    let summary: String = item
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let picker_detail = if summary.is_empty() || prefix_label.is_empty() {
        format!("{prefix_label}{summary}")
    } else {
        format!("{prefix_label} · {summary}")
    };
    let snippet = Arc::new(SnippetEntry {
        name: item.name,
        description: item.description,
        plugin: Arc::clone(plugin),
        origin,
        prefix_label,
        picker_detail,
        prefixes: item.prefixes,
        text: item.body,
        body: SnippetBody(Arc::new(body)),
    });
    Some((snippet, item.scope))
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct SnippetIndex {
    languages: BTreeMap<&'static str, Bucket>,
    /// 命名片段，键为 `snippet:<插件标识>.<名称>`。
    pub(super) names: BTreeMap<String, NamedSnippet>,
    /// 命名片段所属的插件标识和适用的语言，键与 `names` 相同，语言含 `*` 时适用于所有语言。
    pub(super) scopes: BTreeMap<String, (String, BTreeSet<&'static str>)>,
    /// 合并了用户和项目片段后各语言的完整列表，键 `*` 用于没有单独列表的语言。没有用户和项目
    /// 片段时为 `None`，直接使用插件片段。
    merged: Option<BTreeMap<&'static str, Bucket>>,
}

/// 一个命名片段在各语言中的正文。
#[derive(Debug, PartialEq)]
pub(super) struct NamedSnippet {
    /// 片段名称。
    pub(super) name: String,
    /// 各组语言及其正文，各组的语言互不相同，含 `*` 的一组适用于所有语言。
    bodies: Vec<(BTreeSet<&'static str>, SnippetBody)>,
}

impl NamedSnippet {
    /// 返回在语言 `language` 中使用的正文：语言相符的一组，否则为适用于所有语言的一组。
    pub(super) fn body(&self, language: Option<&str>) -> Option<&SnippetBody> {
        let of = |id: &str| {
            (self.bodies.iter())
                .find(|(languages, _)| languages.contains(id))
                .map(|(_, body)| body)
        };
        language.and_then(of).or_else(|| of("*"))
    }
}

#[derive(Debug, Default, PartialEq)]
struct Bucket {
    entries: Vec<Arc<SnippetEntry>>,
    prefixes: Vec<(String, usize, usize)>,
}

impl Bucket {
    fn finish(&mut self) {
        let mut sorted: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .flat_map(|(entry, item)| {
                item.prefixes
                    .iter()
                    .enumerate()
                    .map(move |(prefix, text)| (text.to_lowercase(), entry, prefix))
            })
            .collect();
        sorted.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| self.entries[a.1].prefixes[a.2].cmp(&self.entries[b.1].prefixes[b.2]))
                .then_with(|| a.1.cmp(&b.1))
        });
        sorted.dedup_by(|a, b| {
            a.1 == b.1 && self.entries[a.1].prefixes[a.2] == self.entries[b.1].prefixes[b.2]
        });
        self.prefixes = sorted;
    }

    fn matches<'a>(
        &'a self,
        query: &'a str,
        exact: Option<&'a str>,
    ) -> impl Iterator<Item = (&'a str, &'a Arc<SnippetEntry>)> {
        let from = self
            .prefixes
            .partition_point(|(lower, _, _)| lower.as_str() < query);
        self.prefixes[from..]
            .iter()
            .take_while(move |(lower, _, _)| match exact {
                Some(_) => lower == query,
                None => lower.starts_with(query),
            })
            .map(|&(_, entry, prefix)| {
                let item = &self.entries[entry];
                (item.prefixes[prefix].as_str(), item)
            })
            .filter(move |(prefix, _)| exact.is_none_or(|text| *prefix == text))
    }
}

impl SnippetIndex {
    pub(super) fn is_empty(&self) -> bool {
        self.languages.is_empty() && self.names.is_empty() && self.merged.is_none()
    }

    /// 按用户和项目的片段文件重建各语言的片段列表，`layers` 按优先级从低到高排列。
    ///
    /// 同一层中语言文件优先于 `all.json`。名称相同的条目取代插件和优先级更低的条目，并占据
    /// 被取代条目的位置，值为 `null` 的条目将其隐藏，其余条目排在插件片段之后。
    pub(super) fn apply_user(
        &mut self,
        layers: &[OverrideLayer],
        lookup: impl Fn(&str) -> Option<&'static Language>,
    ) {
        if layers.iter().all(BTreeMap::is_empty) {
            self.merged = None;
            return;
        }
        let mut ids: BTreeSet<&'static str> = self.languages.keys().copied().collect();
        for (stem, file) in layers.iter().flatten() {
            if stem == ALL_LANGUAGES {
                let scopes = file.values().flatten().flat_map(|(_, scope)| scope);
                ids.extend(
                    scopes
                        .filter_map(|id| lookup(id))
                        .map(|language| language.id),
                );
            } else if let Some(language) = lookup(stem) {
                ids.insert(language.id);
            }
        }
        ids.insert("*");
        let merged = ids
            .into_iter()
            .map(|id| (id, self.merge_language(id, layers)))
            .collect();
        self.merged = Some(merged);
    }

    /// 片段 `entry` 是否适用于所有语言：是插件中 `language` 为 `"*"` 且没有 `scope` 的片段，或者
    /// `layers` 的 `all.json` 中没有 `scope` 的片段。
    pub(super) fn for_all_languages(&self, entry: &SnippetEntry, layers: &[OverrideLayer]) -> bool {
        let same = |other: &Arc<SnippetEntry>| std::ptr::eq(&**other, entry);
        let plugin = self.languages.get("*");
        plugin.is_some_and(|bucket| bucket.entries.iter().any(same))
            || (layers.iter().filter_map(|layer| layer.get(ALL_LANGUAGES)))
                .flat_map(|file| file.values().flatten())
                .any(|(other, scope)| scope.is_empty() && same(other))
    }

    /// 同 [`Self::apply_user`]，返回片段列表是否改变。
    pub(super) fn reapply_user(
        &mut self,
        layers: &[OverrideLayer],
        lookup: impl Fn(&str) -> Option<&'static Language>,
    ) -> bool {
        let old = self.merged.take();
        self.apply_user(layers, lookup);
        old != self.merged
    }

    fn merge_language(&self, language: &'static str, layers: &[OverrideLayer]) -> Bucket {
        let global = language == "*";
        let mut names: BTreeMap<&str, Option<&Arc<SnippetEntry>>> = BTreeMap::new();
        for layer in layers {
            let own = (!global).then(|| layer.get(language)).flatten();
            for (name, value) in [layer.get(ALL_LANGUAGES), own]
                .into_iter()
                .flatten()
                .flatten()
            {
                let applies = value.as_ref().is_none_or(|(_, scope)| {
                    scope.is_empty() || (!global && scope.iter().any(|id| id == language))
                });
                if applies {
                    names.insert(name.as_str(), value.as_ref().map(|(entry, _)| entry));
                }
            }
        }
        let plugin = self.languages.get(language).into_iter();
        let plugin = plugin.chain((!global).then(|| self.languages.get("*")).flatten());
        let mut replaced = BTreeSet::new();
        let mut entries = Vec::new();
        for entry in plugin.flat_map(|bucket| &bucket.entries) {
            match names.get(entry.name.as_str()) {
                None => entries.push(Arc::clone(entry)),
                Some(own) => {
                    if replaced.insert(entry.name.as_str()) {
                        entries.extend(own.map(Arc::clone));
                    }
                }
            }
        }
        let added = names.iter().filter(|(name, _)| !replaced.contains(**name));
        entries.extend(added.filter_map(|(_, own)| own.map(Arc::clone)));
        let mut bucket = Bucket {
            entries,
            prefixes: Vec::new(),
        };
        bucket.finish();
        bucket
    }

    /// 返回命名片段 `name` 在语言 `language` 中实际使用的正文：有同名的用户或项目片段时用它的
    /// 正文，否则为插件片段的正文 `body`。
    pub(super) fn resolve(
        &self,
        name: &str,
        body: &SnippetBody,
        language: Option<&str>,
    ) -> SnippetBody {
        let merged = self.merged.as_ref();
        let bucket = language.and_then(|id| merged?.get(id).or_else(|| merged?.get("*")));
        bucket
            .and_then(|bucket| {
                (bucket.entries.iter())
                    .find(|entry| entry.name == name && entry.origin != SnippetOrigin::Plugin)
            })
            .map_or_else(|| body.clone(), |entry| entry.body.clone())
    }

    pub(super) fn add(
        &mut self,
        catalog: &CatalogSnippets,
        plugin: &str,
        source: &Arc<str>,
        lookup: impl Fn(&str) -> Option<&'static Language>,
        problems: &mut Vec<String>,
    ) {
        let mut seen = BTreeSet::new();
        let mut unknown = BTreeSet::new();
        let mut localized_cache = std::collections::HashMap::new();
        for entry in &catalog.entries {
            let key_ptr = Arc::as_ptr(&entry.snippet);
            let snippet = if entry.snippet.plugin == *source {
                Arc::clone(&entry.snippet)
            } else {
                Arc::clone(localized_cache.entry(key_ptr).or_insert_with(|| {
                    let mut localized = (*entry.snippet).clone();
                    localized.plugin = Arc::clone(source);
                    Arc::new(localized)
                }))
            };
            let language = if entry.language.as_ref() == "*" {
                "*"
            } else if let Some(language) = lookup(&entry.language) {
                language.id
            } else {
                if unknown.insert(entry.language.as_ref()) {
                    problems.push(t!(
                        "settings-plugin-unknown-language",
                        id = entry.language.as_ref()
                    ));
                }
                continue;
            };
            let mut added = Vec::new();
            let mut add = |language| {
                added.push(language);
                if seen.insert((language, key_ptr)) {
                    self.languages
                        .entry(language)
                        .or_default()
                        .entries
                        .push(Arc::clone(&snippet));
                }
            };
            if entry.scope.is_empty() {
                add(language);
            } else if language == "*" {
                for id in &entry.scope {
                    if let Some(language) = lookup(id) {
                        add(language.id);
                    }
                }
            } else if entry.scope.iter().any(|id| id == language) {
                add(language);
            }
            if added.is_empty() {
                continue;
            }
            let id = format!("snippet:{plugin}.{}", snippet.name);
            // 片段名称可以含有点号，不同插件的标识与名称可能拼成同一个完整标识。
            if (self.scopes.get(&id)).is_some_and(|(owner, _)| owner != plugin) {
                let message = t!(
                    "settings-plugin-conflict",
                    field = "snippets",
                    target = id.as_str()
                );
                if !problems.contains(&message) {
                    problems.push(message);
                }
                continue;
            }
            let named = self
                .names
                .entry(id.clone())
                .or_insert_with(|| NamedSnippet {
                    name: snippet.name.clone(),
                    bodies: Vec::new(),
                });
            let mut fresh = BTreeSet::new();
            for language in added {
                match (named.bodies.iter()).find(|(languages, _)| languages.contains(language)) {
                    Some((_, body)) if *body != snippet.body => problems.push(t!(
                        "settings-plugin-snippet-duplicate",
                        name = snippet.name.as_str(),
                        language = language
                    )),
                    Some(_) => {}
                    None => {
                        fresh.insert(language);
                    }
                }
            }
            match (named.bodies.iter_mut()).find(|(_, body)| *body == snippet.body) {
                Some((languages, _)) => languages.extend(&fresh),
                None if !fresh.is_empty() => {
                    named.bodies.push((fresh.clone(), snippet.body.clone()));
                }
                None => {}
            }
            (self.scopes.entry(id))
                .or_insert_with(|| (plugin.to_owned(), BTreeSet::new()))
                .1
                .extend(fresh);
        }
    }

    pub(super) fn finish(&mut self) {
        let global: std::collections::BTreeSet<_> = self
            .languages
            .get("*")
            .into_iter()
            .flat_map(|bucket| bucket.entries.iter().map(Arc::as_ptr))
            .collect();
        self.languages.retain(|&id, bucket| {
            if id != "*" && !global.is_empty() {
                bucket
                    .entries
                    .retain(|entry| !global.contains(&Arc::as_ptr(entry)));
            }
            bucket.finish();
            !bucket.entries.is_empty()
        });
    }

    fn buckets(&self, language: &str) -> impl Iterator<Item = &Bucket> {
        let (own, global) = match &self.merged {
            Some(merged) => (merged.get(language).or_else(|| merged.get("*")), None),
            None => (self.languages.get(language), self.languages.get("*")),
        };
        own.into_iter().chain(global)
    }
}

impl App {
    pub(in crate::app) fn snippet_completion_available(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            self.snippets_for_language(doc.highlighter.language().id)
                && doc.readonly_reason().is_none()
                && doc.text().rope().is_some()
        })
    }

    /// 返回命名片段 `id` 在当前文档的语言中插入的正文，有同名的用户或项目片段时用它的正文。
    /// 没有适用于该语言的正文时返回 `None`。
    pub(super) fn named_snippet_body(&self, id: &str) -> Option<SnippetBody> {
        let language = self
            .editor
            .active()
            .map(|doc| doc.highlighter.language().id);
        let snippets = &self.contributions()?.snippets;
        let named = snippets.names.get(id)?;
        let body = named.body(language)?;
        Some(snippets.resolve(&named.name, body, language))
    }

    fn snippet_buckets(&self, language: &str) -> impl Iterator<Item = &Bucket> {
        self.contributions()
            .into_iter()
            .flat_map(move |active| active.snippets.buckets(language))
    }

    pub(in crate::app) fn snippets_for_language(&self, language: &str) -> bool {
        self.snippet_buckets(language)
            .any(|bucket| !bucket.prefixes.is_empty())
    }

    /// 返回光标 `head` 前能作为片段前缀输入的最长一段的起点，`word` 是标识符的起点。
    ///
    /// 片段前缀可以含 `-` 和 `.`：标识符前紧接着这两种字符时，向前取由字母、数字和 `_$-.` 组成、
    /// 总长不超过 `limit` 个字符的一段，依次尝试这一段的开头和其中每个 `-`、`.` 之后的位置，
    /// 返回第一个是语言 `language` 某个片段前缀开头的位置。没有这样的位置时返回 `None`。
    pub(in crate::app) fn snippet_word_start(
        &self,
        language: &str,
        rope: &ropey::Rope,
        (word, head): (usize, usize),
        limit: usize,
    ) -> Option<usize> {
        let joins = |c: char| c == '-' || c == '.';
        if !word
            .checked_sub(1)
            .and_then(|at| rope.get_char(at))
            .is_some_and(joins)
        {
            return None;
        }
        let mut wide = word;
        let mut chars = rope.chars_at(word);
        while head - wide < limit
            && chars
                .prev()
                .is_some_and(|c| c.is_alphanumeric() || joins(c) || c == '_' || c == '$')
        {
            wide -= 1;
        }
        (wide..word)
            .filter(|&at| at == wide || rope.get_char(at - 1).is_some_and(joins))
            .find(|&at| {
                let query = rope.slice(at..head).to_string().to_lowercase();
                self.snippet_completions(language, &query).next().is_some()
            })
    }

    pub(in crate::app) fn snippet_completions<'a>(
        &'a self,
        language: &str,
        query: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a Arc<SnippetEntry>)> {
        self.snippet_buckets(language)
            .flat_map(move |bucket| bucket.matches(query, None))
    }

    /// 精确匹配时只查同一小写键下的原文，避免逐个检查以该缩写开头的较长前缀。
    pub(in crate::app) fn exact_snippets<'a>(
        &'a self,
        language: &str,
        query: &'a str,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a Arc<SnippetEntry>> {
        self.snippet_buckets(language)
            .flat_map(move |bucket| bucket.matches(query, Some(prefix)))
            .map(|(_, entry)| entry)
    }

    /// 返回当前语言列表中的条目。
    pub(crate) fn snippet_picker_entry(&self, mut index: usize) -> Option<&Arc<SnippetEntry>> {
        let active = self.contributions()?;
        for bucket in active
            .snippets
            .buckets(self.editor.active()?.highlighter.language().id)
        {
            if index < bucket.entries.len() {
                return bucket.entries.get(index);
            }
            index -= bucket.entries.len();
        }
        None
    }

    pub(in crate::app) fn language_snippets(&self) -> impl Iterator<Item = &Arc<SnippetEntry>> {
        self.contributions()
            .zip(self.editor.active())
            .into_iter()
            .flat_map(|(active, doc)| active.snippets.buckets(doc.highlighter.language().id))
            .flat_map(|bucket| &bucket.entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_entry(language: &str, body: &str) -> CatalogEntry {
        let spec = SnippetSpec {
            name: "Main".to_owned(),
            prefixes: vec!["main".to_owned()],
            body: body.to_owned(),
            description: String::new(),
            scope: Vec::new(),
        };
        let plugin = Arc::from("C/C++");
        let path = Path::new("main.json");
        let built = build_entry(path, spec, &plugin, SnippetOrigin::Plugin, &mut Vec::new());
        let (snippet, scope) = built.unwrap();
        CatalogEntry {
            snippet,
            language: Arc::from(language),
            scope,
        }
    }

    #[test]
    fn named_snippet_keeps_one_body_per_language() {
        let catalog = CatalogSnippets {
            entries: vec![
                catalog_entry("c", "int main(void) {}"),
                catalog_entry("cpp", "int main() {}"),
                catalog_entry("c", "void main() {}"),
            ],
            ..CatalogSnippets::default()
        };
        let mut index = SnippetIndex::default();
        let mut problems = Vec::new();
        let source = Arc::from("C/C++");
        index.add(
            &catalog,
            "winc.c-cpp",
            &source,
            winc_syntax::by_id,
            &mut problems,
        );
        let duplicate = t!(
            "settings-plugin-snippet-duplicate",
            name = "Main",
            language = "c"
        );
        assert_eq!(problems, [duplicate]);

        let named = &index.names["snippet:winc.c-cpp.Main"];
        let body = |language| named.body(Some(language));
        assert_eq!(body("c"), Some(&catalog.entries[0].snippet.body));
        assert_eq!(body("cpp"), Some(&catalog.entries[1].snippet.body));
        assert_eq!(body("python"), None);
        assert_eq!(
            index.scopes["snippet:winc.c-cpp.Main"].1,
            BTreeSet::from(["c", "cpp"])
        );
    }
}
