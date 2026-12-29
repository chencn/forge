//! 从标记词法范围确定嵌入代码的注释写法。

use std::borrow::Cow;
use std::ops::{ControlFlow, Range};

use limn::TokenKind as L;

use winc_core::text::{Lines, MAX_LINE_BYTES};

use crate::{Language, TokenKind, by_id};

/// 标记文档中嵌入的代码类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Embedded {
    Script,
    Style,
    Wxs,
}

/// 转换标记范围时跨行保留的状态：是否在标签内、标签将开始的嵌入区域和当前所在的嵌入区域。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    tag: bool,
    pending: Option<Embedded>,
    embedded: Option<Embedded>,
    fence: Option<(u8, usize, Option<&'static str>)>,
}

impl State {
    pub(super) fn in_script(self) -> bool {
        matches!(self.embedded, Some(Embedded::Script | Embedded::Wxs))
    }

    pub(super) fn comment_language(self, host: &Language) -> &Language {
        match self.embedded {
            Some(Embedded::Script) => by_id("typescript"),
            Some(Embedded::Style) => by_id("css"),
            Some(Embedded::Wxs) => by_id("wxs"),
            None => self.fence.and_then(|(_, _, id)| by_id(id?)),
        }
        .unwrap_or(host)
    }

    pub(super) fn color(
        &mut self,
        language: &Language,
        source: &str,
        span: &Range<usize>,
        raw: L,
    ) -> Option<TokenKind> {
        let token = &source[span.clone()];
        let prefix = &source[..span.start];
        if matches!(language.id, "liquid" | "nunjucks" | "jinja")
            && self.embedded.is_none()
            && matches!(
                token,
                "{{" | "}}" | "{%" | "%}" | "{{-" | "-}}" | "{%-" | "-%}"
            )
        {
            return Some(TokenKind::Decorator);
        }
        // Handlebars 的定界符可以是三个、四个花括号，或带有空白控制符 `~`：`{{{`、`{{~`、`~}}`。
        if language.id == "handlebars"
            && self.embedded.is_none()
            && (token.starts_with("{{") || token.ends_with("}}"))
            && token.bytes().all(|b| b"{}~".contains(&b))
        {
            return Some(TokenKind::Decorator);
        }
        let language = if language.id == "markdown" {
            if let Some(kind) = self.markdown(source, span, raw) {
                return Some(kind);
            }
            self.comment_language(language)
        } else {
            language
        };
        if matches!(raw, L::Keyword | L::Type) && (prefix.ends_with('<') || prefix.ends_with("</"))
        {
            let kind = if embeds(language) && token.eq_ignore_ascii_case("script") {
                Some(Embedded::Script)
            } else if embeds(language) && token.eq_ignore_ascii_case("style") {
                Some(Embedded::Style)
            } else if language.id == "wxml" && token == "wxs" {
                Some(Embedded::Wxs)
            } else {
                None
            };
            let closes = prefix.ends_with("</");
            if self.embedded.is_none() || (closes && kind == self.embedded) {
                self.tag = true;
                if closes {
                    self.embedded = None;
                } else {
                    self.pending = kind;
                }
                return Some(TokenKind::Tag);
            }
        }
        if self.tag
            && raw == L::Punctuation
            && let Some(end) = token.find('>')
        {
            self.tag = false;
            if let Some(kind) = self.pending.take()
                && source.as_bytes().get((span.start + end).wrapping_sub(1)) != Some(&b'/')
            {
                self.embedded = Some(kind);
            }
        }
        if self.tag && matches!(raw, L::Property | L::Keyword) {
            return Some(TokenKind::Attribute);
        }
        super::color(raw)
    }

    /// 根据围栏范围保存代码块的语言，并区分 Markdown 的行内类别。
    fn markdown(&mut self, source: &str, span: &Range<usize>, raw: L) -> Option<TokenKind> {
        let token = &source[span.clone()];
        let first = *token.as_bytes().first()?;
        if raw == L::Keyword
            && matches!(first, b'`' | b'~')
            && token.len() >= 3
            && token.bytes().all(|byte| byte == first)
            && source[..span.start]
                .rsplit('\n')
                .next()?
                .trim_ascii()
                .is_empty()
        {
            let info = source[span.end..].split('\n').next()?.trim_ascii();
            if let Some((delimiter, width, _)) = self.fence {
                if delimiter == first && token.len() >= width && info.is_empty() {
                    self.fence = None;
                    return Some(TokenKind::String);
                }
            } else {
                self.fence = Some((
                    first,
                    token.len(),
                    crate::fence(info).map(|language| language.id),
                ));
                return Some(TokenKind::String);
            }
        }
        if self.fence.is_some() {
            return None;
        }
        match raw {
            L::Keyword if token.starts_with("**") || token.starts_with("__") => {
                Some(TokenKind::Strong)
            }
            L::Type if token.starts_with(['*', '_']) => Some(TokenKind::Emphasis),
            L::Deleted if token.starts_with("~~") => Some(TokenKind::Emphasis),
            L::Func if token.starts_with('[') => Some(TokenKind::Link),
            _ => None,
        }
    }
}

/// 该语言的文档是否含有按其他语言注释的嵌入代码。
pub(crate) fn embeds(language: &Language) -> bool {
    matches!(
        language.id,
        "html"
            | "astro"
            | "vue"
            | "svelte"
            | "angular"
            | "svg"
            | "wxml"
            | "liquid"
            | "nunjucks"
            | "jinja"
            | "handlebars"
            | "markdown"
            | "mdx"
    )
}

/// 返回 [`language_at`] 能推算的最后一行（不超过第 `last` 行），以及到该行为止是否没有超长行。
pub(crate) fn reach(text: &impl Lines, last: usize) -> (usize, bool) {
    let (mut bytes, mut reach, mut short) = (0, 0, true);
    text.visit_short_lines(0, MAX_LINE_BYTES, |line, _, content| {
        let len = content.map_or(0, str::len);
        if line > last || bytes + len >= crate::limn_cache::EXACT_LIMIT {
            return ControlFlow::Break(());
        }
        bytes += len + 1;
        reach = line;
        short &= content.is_some_and(crate::limn_cache::short);
        ControlFlow::Continue(())
    });
    (reach, short)
}

/// 从文档起点分析到该行，返回该行所在嵌入区域的语言。超过 `budget` 行时返回宿主语言。
pub(crate) fn language_at(
    language: &'static Language,
    text: &impl Lines,
    line: usize,
    budget: usize,
) -> &'static Language {
    if line == 0 || line > budget {
        return language;
    }

    let mut source = String::new();
    let mut target = None;
    text.visit_short_lines(0, MAX_LINE_BYTES, |index, _, content| {
        let content = content.unwrap_or_default();
        if source.len() + content.len() >= crate::limn_cache::EXACT_LIMIT {
            return ControlFlow::Break(());
        }
        if index == line {
            target = Some(source.len());
        }
        source.push_str(content);
        source.push('\n');
        if index == line {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    let Some(target) = target else {
        return language;
    };

    let mut state = State::default();
    let grammar = language.limn.expect("缺少词法规则")();
    limn::each_token_while(&source, Some(grammar), super::registry(language), |token| {
        let (start, end) = token.span();
        if start >= target {
            return false;
        }
        if let Some(span) = crate::limn_cache::clip_to_chars(&source, start, end.min(target)) {
            state.color(language, &source, &span, token.kind);
        }
        true
    });
    state.comment_language(language)
}

/// 选中各行落在开头的 frontmatter 中时，返回其中的首行和末行。分隔行不计入，没有内容行时末行为空。
pub(crate) fn frontmatter(
    text: &impl Lines,
    first: usize,
    last: usize,
    budget: usize,
) -> Option<(usize, Option<usize>)> {
    let open = text.line_prefix(0, MAX_LINE_BYTES);
    if Cow::from(open.slice()).trim_ascii_end() != "---" || first > budget {
        return None;
    }
    let first = first.max(1);
    let mut close = None;
    text.visit_short_lines(1, MAX_LINE_BYTES, |line, _, content| {
        if line > last.max(first) {
            return ControlFlow::Break(());
        }
        if content.is_some_and(|line| line.trim_ascii_end() == "---") {
            close = Some(line);
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    if close.is_some_and(|line| line < first) {
        return None;
    }
    let last = close.map_or(last, |line| last.min(line - 1));
    Some((first, (first <= last).then_some(last)))
}
