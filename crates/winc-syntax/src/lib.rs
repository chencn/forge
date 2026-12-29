//! 文档词法高亮。limn 连续分析代码并缓存行内着色范围。
//!
//! [`Highlighter`] 按需要分析文档，编辑后失效受影响的范围。着色类别由本库提供，颜色由主题决定。

pub mod brackets;

pub use brackets::{BracketPosition, Brackets, Guide, ParseContext, ParsedBracket};

pub mod columns;

/// 语言定义中与编辑和词法分析共用的类型和解析函数。
#[doc(hidden)]
pub mod definition;
mod lang;
mod lexer;
mod limn_cache;
mod limn_tokens;

/// 注册和管理运行时语言。
pub mod runtime;
pub use runtime::{LanguageRegistry, LanguageStatus};

pub use limn_cache::{highlight_block, highlight_typst_code};

use std::borrow::Cow;

use winc_core::Selection;
use winc_core::text::Lines;
/// 着色时一行最多分析的字符数，见 [`winc_core::text::MAX_LINE_CHARS`]；调用方据此跳过更长的行。
pub use winc_core::text::MAX_LINE_CHARS;

pub use lang::{
    FileAssociations, FileNames, Language, LanguageDefinition, by_id, detect,
    detect_with_first_line, fence, find, languages, set_extension_languages,
    unrecognized_extension,
};
pub use lexer::{Token, TokenKind};

/// 一个文档的词法缓存。
#[derive(Debug, Clone)]
pub struct Highlighter {
    language: &'static Language,
    rules: &'static Language,
    cache: Option<Box<limn_cache::Cache>>,
    runtime: Option<Box<Runtime>>,
}

/// 已分析的行所用的词法上下文，供同一文档版本内的显示缓存使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenContext(usize, u64);

impl TokenContext {
    /// 该行是否从文件开头起逐行分析得到，而不是在远处的窗口中近似分析的。
    pub fn is_exact(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug, Clone)]
struct Runtime {
    registry: LanguageRegistry,
    id: String,
    generation: Option<u64>,
    pending: bool,
}

impl Highlighter {
    /// 创建指定语言的文档词法缓存。
    pub fn new(language: &'static Language) -> Self {
        let rules = language.rules();
        let cache = rules.limn.map(|_| Box::default());
        let runtime = runtime::has_builtin_rules(rules.id).then(|| {
            Box::new(Runtime {
                registry: runtime::builtin().clone(),
                id: rules.id.to_owned(),
                generation: None,
                pending: false,
            })
        });
        Self {
            language,
            rules,
            cache,
            runtime,
        }
    }

    /// 选用由调用方持有的运行时语言。传入的语言元数据继续用于编辑功能。
    pub fn with_runtime(language: &'static Language, registry: LanguageRegistry, id: &str) -> Self {
        Self {
            language,
            rules: language,
            cache: None,
            runtime: Some(Box::new(Runtime {
                registry,
                id: id.to_owned(),
                generation: None,
                pending: false,
            })),
        }
    }

    fn refresh_runtime(&mut self) -> bool {
        let Some(runtime) = &mut self.runtime else {
            return false;
        };
        let generation = runtime.registry.generation();
        if runtime.generation == Some(generation) {
            return false;
        }
        let (source, pending) = runtime.registry.select(&runtime.id);
        self.cache = source.map(|source| Box::new(limn_cache::Cache::with_runtime(source)));
        runtime.generation = Some(generation);
        runtime.pending = pending;
        true
    }

    fn runtime_pending(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|runtime| runtime.pending || runtime.registry.pending())
    }

    fn current_cache(&self) -> Option<&limn_cache::Cache> {
        if self
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.generation != Some(runtime.registry.generation()))
        {
            return None;
        }
        self.cache.as_deref()
    }

    /// 返回创建时传入的语言规则。
    pub fn language(&self) -> &'static Language {
        self.language
    }

    /// 检查词法缓存是否已使用指定的运行时注册表。
    pub fn uses_runtime(&self, registry: Option<&LanguageRegistry>) -> bool {
        self.runtime.as_ref().map(|runtime| &runtime.registry) == registry
    }

    /// 返回影响词法范围的运行时定义版本。
    pub fn syntax_revision(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(0, |runtime| runtime.registry.generation())
    }

    /// 将词法分析推进到第 `line` 行。运行时语言仍在编译、高亮暂不可用时返回 `false`。
    pub fn prepare(&mut self, text: &impl Lines, line: usize) -> bool {
        self.refresh_runtime();
        if let Some(cache) = &mut self.cache {
            cache.prepare(
                self.rules,
                text,
                line.min(text.line_count().saturating_sub(1)),
            );
        }
        !self.runtime_pending()
    }

    /// 判断位置 `pos` 处的引号是否结束它所在的字符串（光标在字符串内、正停在结束引号之前）。
    ///
    /// 推算的行数或单行字符数超过上限时返回 `false`。纯文本中的双引号按反斜杠转义计算。
    pub fn closes_quote(&self, text: &impl Lines, pos: usize, budget: usize) -> bool {
        let line = text.line_of(pos);
        let col = pos - text.line_start(line);
        let content = text.line_content(line);
        let slice = content.slice();
        if col >= slice.len_chars() || slice.len_chars() > MAX_LINE_CHARS {
            return false;
        }
        let at = slice.char_to_byte(col);
        let source = slice
            .as_str()
            .map_or_else(|| Cow::Owned(slice.to_string()), Cow::Borrowed);
        let bytes = source.as_bytes();
        if !matches!(bytes[at], b'"' | b'\'' | b'`') {
            return false;
        }
        if let Some(cache) = self.current_cache() {
            if (bytes[at] == b'\'' && !self.language.single_quote_string)
                || (bytes[at] == b'`' && !self.language.backtick_string)
            {
                return false;
            }
            return cache.closes_quote(self.rules, text, line, at, budget);
        }
        if bytes[at] != b'"' {
            return false;
        }
        let (mut quoted, mut escaped) = (false, false);
        for &byte in &bytes[..at] {
            if byte == b'"' && !escaped {
                quoted = !quoted;
            }
            escaped = byte == b'\\' && !escaped;
        }
        quoted && !escaped
    }

    /// 分析指定范围内可精确分析的行，返回值同 [`Self::prepare`]。
    pub fn prepare_exact_range(
        &mut self,
        text: &impl Lines,
        range: std::ops::Range<usize>,
    ) -> bool {
        self.refresh_runtime();
        if let Some(cache) = &mut self.cache {
            cache.prepare_exact_range(self.rules, text, range);
        }
        !self.runtime_pending()
    }

    /// 返回已分析的行是否从字符串、注释或其他跨行结构内开始。
    pub fn known_quoted(&self, line: usize) -> Option<bool> {
        self.current_cache()
            .map_or(Some(false), |cache| cache.quoted(line))
    }

    /// 返回该行缓存使用的词法上下文，供视图判断能否复用已排好的结果。
    pub fn token_context(&self, line: usize) -> Option<TokenContext> {
        let from = match self.current_cache() {
            Some(cache) => cache.context(line)?,
            None if self.runtime_pending() => return None,
            None => 0,
        };
        Some(TokenContext(from, self.syntax_revision()))
    }

    /// 将已分析的行内着色范围写入 `out`，尚未分析时返回 `false`。
    pub fn known_tokens(&self, line: usize, out: &mut Vec<Token>) -> bool {
        self.known_tokens_for(line, out, limn_cache::Read::Color)
    }

    /// 读取已分析的范围，正则字面量按字符串返回。
    pub fn known_code_tokens(&self, line: usize, out: &mut Vec<Token>) -> bool {
        self.known_tokens_for(line, out, limn_cache::Read::Code)
    }

    fn known_tokens_for(&self, line: usize, out: &mut Vec<Token>, read: limn_cache::Read) -> bool {
        out.clear();
        self.current_cache()
            .is_none_or(|cache| cache.read(line, out, read).is_some())
    }

    /// 按需分析第 `line` 行，将行内着色范围写入 `out`。
    pub fn tokens(&mut self, text: &impl Lines, line: usize, out: &mut Vec<Token>) {
        self.tokens_for(text, line, out, limn_cache::Read::Color);
    }

    /// 按需分析一行，正则字面量按字符串返回，供定义和用法识别使用。
    pub fn code_tokens(&mut self, text: &impl Lines, line: usize, out: &mut Vec<Token>) {
        self.tokens_for(text, line, out, limn_cache::Read::Code);
    }

    fn tokens_for(
        &mut self,
        text: &impl Lines,
        line: usize,
        out: &mut Vec<Token>,
        read: limn_cache::Read,
    ) {
        out.clear();
        if line >= text.line_count() {
            return;
        }
        self.prepare(text, line);
        // 直接读取 prepare 刚补齐的缓存。分析中遇到的嵌入语言会在后台开始编译，编译完成时注册表
        // 版本号增加，此时缓存仍是本次分析的结果，下次分析时再按新版本重建。
        if let Some(cache) = &self.cache {
            cache.read(line, out, read);
        }
    }

    /// 在第 `line` 行发生编辑后，丢弃可能受影响的状态与着色范围。
    pub fn invalidate_from(&mut self, line: usize) {
        if let Some(cache) = &mut self.cache {
            cache.invalidate_from(self.rules, line);
        }
    }

    /// 标记改动范围及未改动后缀在两个版本中的起始行。
    pub fn invalidate_edit(
        &mut self,
        text: &impl Lines,
        line: usize,
        old_suffix: usize,
        new_suffix: usize,
    ) {
        if let Some(cache) = &mut self.cache {
            cache.invalidate_edit(self.rules, text, line, old_suffix, new_suffix);
        }
    }

    /// 为 `lines`（升序）各行依次调用 [`Self::comment_scope`] 之前预先分析文档，之后的调用不再各自
    /// 从头分析。返回这些调用应使用的 `budget`：超出它的行推算不出嵌入代码的语言。
    ///
    /// 语言不含嵌入代码，或者只有一两行的语言尚未在缓存中时不分析，返回原来的 `budget`。
    pub fn prepare_comment_scopes(
        &mut self,
        text: &impl Lines,
        lines: &[usize],
        budget: usize,
    ) -> usize {
        let Some(&last) = lines.last() else {
            return budget;
        };
        if !limn_tokens::markup::embeds(self.rules) {
            return budget;
        }
        let cache = self.current_cache();
        let cached =
            |line: usize| cache.is_some_and(|c| c.comment_language(self.rules, line).is_some());
        if lines.iter().filter(|&&line| !cached(line)).nth(2).is_none() {
            return budget;
        }
        let (reach, short) = limn_tokens::markup::reach(text, last.min(budget));
        // 词法缓存在超长行之后重新开始，与 `language_at` 推算的语言可能不同，此时不预先分析。
        let known = |line: usize| {
            let end = text.line_byte_end(line);
            line <= reach && end.is_some_and(|end| end < limn_cache::EXACT_LIMIT)
        };
        if short && let Some(&line) = lines.iter().rfind(|&&line| known(line)) {
            self.prepare(text, line);
        }
        // frontmatter 按原来的 `budget` 查找。
        if self.rules.first_line { budget } else { reach }
    }

    /// 返回切换注释时处理的选区和注释所用的语言（选区第一行所在那段代码的语言）。
    ///
    /// Astro frontmatter 两端的 `---` 分隔行不参与：选区从开头的分隔行开始时从下一行算起，从
    /// frontmatter 中开始时到结束的分隔行之前为止。分隔行注释后 frontmatter 不再闭合，之后的
    /// 模板会被当作 TypeScript。选区只含分隔行时选区为 `None`。
    pub fn comment_scope(
        &self,
        text: &impl Lines,
        sel: Selection,
        budget: usize,
    ) -> (Option<Selection>, &'static Language) {
        let language = self.language;
        let rules = self.rules;
        let (first, last) = winc_core::edit::selected_lines(text, sel);
        if let Some(cache) = self.current_cache()
            && limn_tokens::markup::embeds(rules)
        {
            if rules.first_line
                && let Some((start, end)) =
                    limn_tokens::markup::frontmatter(text, first, last, budget)
            {
                let code = by_id("typescript").unwrap_or(language);
                return (
                    end.map(|end| {
                        if start == first && end == last {
                            sel
                        } else {
                            Selection::new(text.line_start(start), text.line_end(end))
                        }
                    }),
                    code,
                );
            }
            let code = cache
                .comment_language(rules, first)
                .unwrap_or_else(|| limn_tokens::markup::language_at(rules, text, first, budget));
            return (
                Some(sel),
                if std::ptr::eq(code, rules) {
                    language
                } else {
                    code
                },
            );
        }
        (Some(sel), language)
    }

    /// 切换第 `line` 行起的行注释时，返回代替文档语言的注释写法所属的语言。
    ///
    /// JSX 标签之间的 `//` 会显示为文字，该处只能使用 `{/* */}`，与 MDX 相同。其余位置返回 `None`。
    pub fn jsx_comment_language(&self, line: usize) -> Option<&'static Language> {
        let jsx = self.current_cache()?.in_jsx_text(line);
        jsx.then(|| by_id("mdx")).flatten()
    }
}

#[cfg(test)]
mod tests;
