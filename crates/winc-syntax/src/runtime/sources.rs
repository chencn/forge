//! 解析定义并按窗口组合语言和共用片段。

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::scanner::Compiled;
use super::{Entry, Job, LanguageRegistry, MAX_LANGUAGES, read_definition};
use crate::definition::{self, Def, Item, Program};

/// 已解析的运行时语言定义，可在多个窗口间共用。
#[derive(Debug)]
pub struct ParsedLanguage(pub(super) Arc<Def>);

impl ParsedLanguage {
    /// 解析语言定义，暂不编译词法规则。
    ///
    /// # Errors
    ///
    /// 定义不合法或超长时返回位置和原因。
    pub fn parse(file: &Path, source: &str) -> Result<Self, String> {
        let definition = read_definition(file, source)?;
        if definition.id.is_empty()
            || !definition.id.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-_".contains(&byte)
            })
            || definition.limn.is_some()
        {
            return Err(format!(
                "{}:1: expected a runtime language id and rules",
                file.display()
            ));
        }
        Ok(Self(Arc::new(definition)))
    }

    /// 返回语言文件提供的定义。
    pub fn definition(&self) -> &Def {
        &self.0
    }
}

/// 已解析的共用片段文件。
#[derive(Debug)]
pub struct ParsedFragments {
    file: PathBuf,
    fragments: HashMap<String, Arc<[Item]>>,
}

impl ParsedFragments {
    /// 解析共用片段，暂不展开规则。
    ///
    /// # Errors
    ///
    /// 文件格式不合法或超长时返回位置和原因。
    pub fn parse(file: &Path, source: &str) -> Result<Self, String> {
        let definition = read_fragments(file, source)?;
        Ok(Self {
            file: definition.file,
            fragments: definition
                .fragments
                .into_iter()
                .map(|(name, rules)| (name, Arc::from(rules)))
                .collect(),
        })
    }
}

pub(super) fn read_fragments(file: &Path, source: &str) -> Result<Def, String> {
    let definition = read_definition(file, source)?;
    if !definition.id.is_empty() || definition.fragments.is_empty() || !definition.modes.is_empty()
    {
        return Err(format!(
            "{}:1: expected a file containing fragments",
            file.display()
        ));
    }
    Ok(definition)
}

/// 一个窗口采用的已解析定义。定义的集合发生变化时才重置词法缓存。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GrammarSources {
    languages: HashMap<String, Arc<Def>>,
    fragments: HashMap<String, Arc<[Item]>>,
}

impl GrammarSources {
    /// 加入一种语言。
    ///
    /// # Errors
    ///
    /// 语言数量超过注册表上限时返回错误。
    pub fn insert_language(&mut self, language: &ParsedLanguage) -> Result<(), String> {
        let def = language.definition();
        if self.languages.len() >= MAX_LANGUAGES && !self.languages.contains_key(&def.id) {
            return Err(format!("{}:1: registry is full", def.file.display()));
        }
        self.languages.insert(def.id.clone(), language.0.clone());
        Ok(())
    }

    /// 加入共用片段。已有文件提供的同名片段优先。
    ///
    /// # Errors
    ///
    /// 片段重名或数量超过注册表上限时返回错误。
    pub fn insert_fragments(&mut self, file: &ParsedFragments) -> Result<(), String> {
        if let Some(name) = file
            .fragments
            .keys()
            .filter(|name| self.fragments.contains_key(*name))
            .min()
        {
            return Err(format!(
                "{}:1: duplicate shared fragment `{name}`",
                file.file.display()
            ));
        }
        if self.fragments.len() + file.fragments.len() > MAX_LANGUAGES {
            return Err(format!(
                "{}:1: too many shared fragments",
                file.file.display()
            ));
        }
        self.fragments.extend(
            file.fragments
                .iter()
                .map(|(name, rules)| (name.clone(), rules.clone())),
        );
        Ok(())
    }

    /// 返回用于编辑的完整定义，包括继承的元数据。
    ///
    /// # Errors
    ///
    /// 继承关系无法解析时返回位置和原因。
    pub fn definition(&self, id: &str) -> Result<Option<Cow<'_, Def>>, String> {
        self.languages
            .get(id)
            .map(|def| {
                if def.extends.is_none() {
                    Ok(Cow::Borrowed(def.as_ref()))
                } else {
                    definition::resolve_metadata(def, &self.languages).map(Cow::Owned)
                }
            })
            .transpose()
    }

    /// 在当前线程上编译一种语言的词法规则，只报告结果，不保留编译产物。没有该语言时返回 `Ok`。
    ///
    /// # Errors
    ///
    /// 继承关系、片段引用或规则无法编译时返回位置和原因。
    pub fn compile(&self, id: &str) -> Result<(), String> {
        let Some(def) = self.languages.get(id) else {
            return Ok(());
        };
        definition::resolve(def, &self.languages)
            .and_then(|def| Program::from_definition(&def, &self.fragments))
            .and_then(Compiled::new)
            .map(drop)
    }

    /// 移除该标识的语言定义。
    pub fn remove(&mut self, id: &str) {
        self.languages.remove(id);
    }

    /// 是否没有语言需要着色。
    pub fn is_empty(&self) -> bool {
        self.languages.is_empty()
    }
}

impl LanguageRegistry {
    /// 原位替换当前定义，已经启动的旧编译结果不再生效。
    pub fn replace_sources(&self, sources: &GrammarSources) {
        let mut data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        for old in data.entries.values() {
            *old.job.lock().unwrap_or_else(PoisonError::into_inner) = Job::Removed;
        }
        data.entries = sources
            .languages
            .iter()
            .map(|(id, definition)| {
                (
                    id.clone(),
                    Arc::new(Entry {
                        definition: definition.clone(),
                        job: Mutex::default(),
                    }),
                )
            })
            .collect();
        data.fragments = sources.fragments.clone();
        data.grammars = None;
        drop(data);
        self.0.changed();
    }
}
