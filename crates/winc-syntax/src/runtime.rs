//! 可由窗口持有和更新的语言定义。

mod colors;
mod matcher;
mod scanner;
mod sources;

pub use sources::{GrammarSources, ParsedFragments, ParsedLanguage};

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::definition::{self, Def, Item, Program};
use crate::{Highlighter, TokenKind};

/// 单份语言或片段定义的最大字节数。
pub const MAX_DEFINITION_BYTES: usize = 64 * 1024;
const MAX_LANGUAGES: usize = 64;
/// limn 没有语法、用内嵌规则着色的内置语言：id 与规则。
const BUILTIN: [(&str, &str); 1] = [("d", include_str!("runtime/d.syntax"))];

/// 运行时语言的编译进度。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageStatus {
    /// 未注册或已移除。
    Missing,
    /// 已注册，尚未请求着色。
    Registered,
    /// 正在后台编译。
    Compiling,
    /// 可以着色。
    Ready,
    /// 定义无法编译，值为文件、行号和原因。
    Error(String),
}

#[derive(Debug, Default)]
enum Job {
    #[default]
    Idle,
    Pending,
    Ready(Arc<scanner::Compiled>),
    Failed(String),
    Removed,
}

#[derive(Debug)]
struct Entry {
    definition: Arc<Def>,
    job: Mutex<Job>,
}

#[derive(Default)]
struct Data {
    entries: HashMap<String, Arc<Entry>>,
    fragments: HashMap<String, Arc<[Item]>>,
    grammars: Option<Arc<limn::Registry>>,
}

#[derive(Default)]
struct Inner {
    data: Mutex<Data>,
    generation: AtomicU64,
    pending: AtomicUsize,
    waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

/// 一组可注册、替换和移除的语言。克隆的句柄共用同一组定义。
/// 指向同一注册表的句柄相等。
#[derive(Clone, Default)]
pub struct LanguageRegistry(Arc<Inner>);

impl PartialEq for LanguageRegistry {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LanguageRegistry {}

impl std::fmt::Debug for LanguageRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanguageRegistry")
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

impl LanguageRegistry {
    /// 创建独立的语言集合。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置编译完成或定义改变时通知编辑器的回调。
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self.0.waker.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(wake));
    }

    /// 注册或替换一份定义。返回定义中写出的语言 id。
    ///
    /// # Errors
    ///
    /// 定义无法解析、没有有效的 id 或超过容量时，返回文件、行号和原因。
    pub fn register(&self, file: &Path, source: &str) -> Result<String, String> {
        let definition = ParsedLanguage::parse(file, source)?.0;
        let id = definition.id.clone();
        let mut data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        if data.entries.len() >= MAX_LANGUAGES && !data.entries.contains_key(&id) {
            return Err(format!("{}:1: registry is full", file.display()));
        }
        let previous = data.entries.insert(
            id.clone(),
            Arc::new(Entry {
                definition,
                job: Mutex::default(),
            }),
        );
        if let Some(previous) = previous {
            *previous.job.lock().unwrap_or_else(PoisonError::into_inner) = Job::Removed;
        }
        data.invalidate_dependants(&id);
        data.grammars = None;
        drop(data);
        self.0.changed();
        Ok(id)
    }

    /// 注册共用的定义片段。已有同名片段时替换。
    ///
    /// # Errors
    ///
    /// 文件无法解析、含有语言定义或超过容量时，返回文件、行号和原因。
    pub fn register_fragments(&self, file: &Path, source: &str) -> Result<(), String> {
        let definition = sources::read_fragments(file, source)?;
        let mut data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        let new = definition
            .fragments
            .keys()
            .filter(|name| !data.fragments.contains_key(*name))
            .count();
        if data.fragments.len() + new > MAX_LANGUAGES {
            return Err(format!("{}:1: too many shared fragments", file.display()));
        }
        data.fragments.extend(
            definition
                .fragments
                .into_iter()
                .map(|(name, rules)| (name, Arc::from(rules))),
        );
        for entry in data.entries.values_mut() {
            let definition = entry.definition.clone();
            *entry.job.lock().unwrap_or_else(PoisonError::into_inner) = Job::Removed;
            *entry = Arc::new(Entry {
                definition,
                job: Mutex::default(),
            });
        }
        data.grammars = None;
        drop(data);
        self.0.changed();
        Ok(())
    }

    /// 移除一种语言并清除相关的词法规则。
    pub fn remove(&self, id: &str) -> bool {
        let mut data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = data.entries.remove(id) else {
            return false;
        };
        *entry.job.lock().unwrap_or_else(PoisonError::into_inner) = Job::Removed;
        data.invalidate_dependants(id);
        data.grammars = None;
        drop(data);
        self.0.changed();
        true
    }

    /// 查询一种语言的编译进度。
    pub fn status(&self, id: &str) -> LanguageStatus {
        let data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        data.entries
            .get(id)
            .map_or(LanguageStatus::Missing, |entry| entry.status())
    }

    /// 返回已注册语言的定义元数据。
    pub fn definition(&self, id: &str) -> Option<Def> {
        let data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        data.entries
            .get(id)
            .map(|entry| (*entry.definition).clone())
    }

    /// 建立文档缓存。首次请求分词时才编译所选语言。
    pub fn highlighter(&self, id: &str) -> Highlighter {
        Highlighter::with_runtime(
            crate::by_id(id).unwrap_or_else(|| crate::detect("")),
            self.clone(),
            id,
        )
    }

    pub(crate) fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    pub(crate) fn pending(&self) -> bool {
        self.0.pending.load(Ordering::Acquire) != 0
    }

    /// 返回语言 `id` 的语法，尚未编译时就地编译。用于只着色一次、不会等后台编译完再重画的
    /// 代码块，只对内嵌规则这样的小定义使用。
    pub(crate) fn select_now(&self, id: &str) -> Option<Source> {
        let entry = (self.0.data.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .get(id)
            .cloned()?;
        if entry.status() == LanguageStatus::Registered {
            // 编译时不持有任务的锁：编译要读注册表，而查询状态在持有注册表时取任务的锁。
            let compiled = self.0.compile(&entry);
            let mut job = entry.job.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(*job, Job::Idle) {
                *job = compiled;
                drop(job);
                self.0.changed();
            }
        }
        self.select(id).0
    }

    pub(crate) fn select(&self, id: &str) -> (Option<Source>, bool) {
        let mut data = self.0.data.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = data.entries.get(id).cloned() else {
            return (None, false);
        };
        let status = entry.status();
        if status == LanguageStatus::Registered {
            self.0.start(&entry);
            return (None, true);
        }
        if status != LanguageStatus::Ready {
            return (None, status == LanguageStatus::Compiling);
        }
        if data.grammars.is_none() {
            let weak = Arc::downgrade(&self.0);
            let grammars = data.entries.values().map(|entry| {
                let weak = weak.clone();
                let entry = entry.clone();
                let id = entry.definition.id.clone();
                limn::Grammar::new(&id, &[], move |source, emitter| {
                    let compiled = {
                        let job = entry.job.lock().unwrap_or_else(PoisonError::into_inner);
                        match &*job {
                            Job::Ready(compiled) => Some(compiled.clone()),
                            _ => None,
                        }
                    };
                    if let Some(compiled) = compiled {
                        compiled.scan(source, emitter);
                    } else if let Some(inner) = weak.upgrade() {
                        inner.start(&entry);
                    }
                })
            });
            data.grammars = Some(Arc::new(limn::lang::all().with(grammars)));
        }
        let grammars = data.grammars.as_ref().expect("词法规则已组装").clone();
        let source = grammars
            .lookup(id)
            .cloned()
            .map(|grammar| Source { grammar, grammars });
        (source, false)
    }
}

impl Data {
    /// 派生语言使用完整的父定义，父定义变化后须重新编译。
    fn invalidate_dependants(&mut self, id: &str) {
        let mut changed = vec![id.to_owned()];
        for _ in 0..5 {
            let before = changed.len();
            for entry in self.entries.values_mut() {
                let def = &entry.definition;
                if def
                    .extends
                    .as_ref()
                    .is_some_and(|parent| changed.contains(parent))
                    && !changed.contains(&def.id)
                {
                    changed.push(def.id.clone());
                    let definition = def.clone();
                    *entry.job.lock().unwrap_or_else(PoisonError::into_inner) = Job::Removed;
                    *entry = Arc::new(Entry {
                        definition,
                        job: Mutex::default(),
                    });
                }
            }
            if changed.len() == before {
                break;
            }
        }
    }
}

impl Entry {
    fn status(&self) -> LanguageStatus {
        match &*self.job.lock().unwrap_or_else(PoisonError::into_inner) {
            Job::Idle => LanguageStatus::Registered,
            Job::Pending => LanguageStatus::Compiling,
            Job::Ready(_) => LanguageStatus::Ready,
            Job::Failed(error) => LanguageStatus::Error(error.clone()),
            Job::Removed => LanguageStatus::Missing,
        }
    }
}

impl Inner {
    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = waker {
            wake();
        }
    }

    /// 按当前注册的定义和片段编译 `entry`。
    fn compile(&self, entry: &Entry) -> Job {
        let (definitions, fragments) = {
            let data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
            let definitions: HashMap<_, _> = data
                .entries
                .iter()
                .map(|(id, entry)| (id.clone(), entry.definition.clone()))
                .collect();
            (definitions, data.fragments.clone())
        };
        let compiled = definition::resolve(&entry.definition, &definitions)
            .and_then(|def| Program::from_definition(&def, &fragments))
            .and_then(scanner::Compiled::new);
        match compiled {
            Ok(compiled) => Job::Ready(Arc::new(compiled)),
            Err(error) => Job::Failed(error),
        }
    }

    fn start(self: &Arc<Self>, entry: &Arc<Entry>) {
        let mut job = entry.job.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*job, Job::Idle) {
            return;
        }
        *job = Job::Pending;
        self.pending.fetch_add(1, Ordering::AcqRel);
        let inner = self.clone();
        let worker_entry = entry.clone();
        let result = std::thread::Builder::new()
            .name("winc-syntax".into())
            .spawn(move || {
                let compiled = inner.compile(&worker_entry);
                let mut job = worker_entry
                    .job
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                inner.pending.fetch_sub(1, Ordering::AcqRel);
                if matches!(*job, Job::Removed) {
                    return;
                }
                *job = compiled;
                drop(job);
                inner.changed();
            });
        if let Err(error) = result {
            self.pending.fetch_sub(1, Ordering::AcqRel);
            *job = Job::Failed(format!("{}:1: {error}", entry.definition.file.display()));
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn read_definition(path: &Path, source: &str) -> Result<Def, String> {
    if source.len() > MAX_DEFINITION_BYTES {
        return Err(format!(
            "{}:1: definition exceeds {MAX_DEFINITION_BYTES} bytes",
            path.display()
        ));
    }
    definition::parse_text(path, source)
}

/// 内置语言 `id` 是否用内嵌规则着色。
pub(crate) fn has_builtin_rules(id: &str) -> bool {
    BUILTIN.iter().any(|(builtin, _)| *builtin == id)
}

/// 返回持有内嵌规则的注册表，各语言首次使用时才编译。
pub(crate) fn builtin() -> &'static LanguageRegistry {
    static REGISTRY: OnceLock<LanguageRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let registry = LanguageRegistry::new();
        for (id, source) in BUILTIN {
            let _ = registry.register(Path::new(&format!("{id}.syntax")), source);
        }
        registry
    })
}

#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) grammar: limn::Grammar,
    pub(crate) grammars: Arc<limn::Registry>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Source").field(&self.grammar.name()).finish()
    }
}

impl Source {
    pub(crate) fn each(
        &self,
        text: &str,
        checkpoint: &limn::Checkpoint,
        mut emit: impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
        mut save: impl FnMut(usize, &limn::Checkpoint) -> bool,
    ) {
        colors::scan(text, &self.grammars, || {
            let stopped = Cell::new(false);
            limn::scan_from(
                text,
                0,
                checkpoint,
                Some(&self.grammar),
                Some(&self.grammars),
                |token| {
                    if stopped.get() {
                        return;
                    }
                    let (start, end) = token.span();
                    let continued = colors::read(
                        start..end,
                        crate::limn_tokens::color(token.kind),
                        |span, kind| {
                            let flags = if matches!(
                                kind,
                                Some(TokenKind::String | TokenKind::Escape | TokenKind::Comment)
                            ) {
                                crate::limn_tokens::NO_BRACKETS
                            } else {
                                0
                            };
                            emit(span, kind, flags)
                        },
                    );
                    stopped.set(!continued);
                },
                |offset, checkpoint| !stopped.get() && save(offset, checkpoint),
            );
        });
    }
}

pub(crate) use colors::quoted;

#[cfg(test)]
pub(crate) mod tests;
