//! 转换 limn 的连续词法范围，保留正则字面量的范围供编辑功能使用。

use std::cell::{Cell, RefCell};
use std::ops::Range;

use limn::TokenKind as L;

use crate::{Language, TokenKind, limn_cache::clip_to_chars};

mod jsx;
mod makefile;
pub(crate) mod markup;

/// 正则字面量的内容及其定界符。
pub(crate) const REGEX: u8 = 1;
/// 该范围的括号不参与代码配对。
pub(crate) const NO_BRACKETS: u8 = 2;

/// 范围转换跨行保留的状态，与 limn 的续扫状态一起保存在行首。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    jsx: jsx::Jsx,
    markup: markup::State,
    make: makefile::State,
    /// 位于 `/**` 与 `*/` 之间。
    doc: bool,
}

impl State {
    pub(crate) fn is_initial(&self) -> bool {
        !self.doc
            && self.jsx.is_initial()
            && self.markup == markup::State::default()
            && self.make == makefile::State::default()
    }

    /// 文档注释中只保留标签与类型的类别，其余范围一律归为注释。
    fn doc_comment(&mut self, token: &str, kind: L) -> L {
        if kind == L::Comment {
            self.doc = !token.contains("*/") && (self.doc || token.starts_with("/**"));
            kind
        } else if self.doc && !matches!(kind, L::Keyword | L::Type) {
            L::Comment
        } else {
            kind
        }
    }

    pub(crate) fn comment_language(&self, host: &'static Language) -> &'static Language {
        self.markup.comment_language(host)
    }

    pub(crate) fn in_jsx_text(&self) -> bool {
        self.jsx.in_text()
    }
}

/// 从 `base` 处的续扫状态开始分析，依次给出转换后的范围，并在每个可续扫的行首调用 `save`。
/// 任一回调返回 `false` 时停止。
pub(crate) fn each_from(
    language: &Language,
    source: &str,
    base: usize,
    checkpoint: &limn::Checkpoint,
    initial: &State,
    mut emit: impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
    mut save: impl FnMut(usize, &limn::Checkpoint, &State) -> bool,
) {
    let grammar = language.limn.expect("缺少词法规则")();
    if language.id == "makefile" {
        makefile::each_from(
            source,
            grammar,
            base,
            checkpoint,
            initial.make,
            emit,
            |offset, checkpoint, make| {
                save(
                    offset,
                    checkpoint,
                    &State {
                        make,
                        ..State::default()
                    },
                )
            },
        );
        return;
    }
    let registry = registry(language);
    let state = RefCell::new(initial.clone());
    convert(language, source, base, &state, &mut emit, |_, scan| {
        let stopped = Cell::new(false);
        limn::scan_from(
            &source[base..],
            base,
            checkpoint,
            Some(grammar),
            registry,
            |token| {
                let (start, end) = token.span();
                if !stopped.get()
                    && let Some(span) = clip_to_chars(source, start, end)
                {
                    stopped.set(!scan(span, token.kind));
                }
            },
            |offset, checkpoint| !stopped.get() && save(offset, checkpoint, &state.borrow()),
        );
    });
}

/// 含有嵌入代码的语言按名称查找嵌入区域的规则。
pub(crate) fn registry(language: &Language) -> Option<&'static limn::Registry> {
    (markup::embeds(language) || language.id == "php").then(limn::lang::all)
}

/// 把 `scan` 给出的 limn 范围转换成编辑器的着色范围，`first` 之前的范围只用于推算状态。
fn convert(
    language: &Language,
    source: &str,
    first: usize,
    state: &RefCell<State>,
    emit: &mut impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
    scan: impl FnOnce(usize, &mut dyn FnMut(Range<usize>, L) -> bool),
) {
    let grammar = language.limn.expect("缺少词法规则")();
    let markup = markup::embeds(language) || language.id == "xml";
    let regex_flags: &[u8] = match grammar.name() {
        "js" | "jsx" | "ts" | "tsx" | "arkts" | "html" | "astro" | "vue" | "svelte" | "angular"
        | "svg" | "wxml" | "liquid" | "nunjucks" | "jinja" | "handlebars" | "mdx" => b"dgimsuvy",
        "rb" => b"imxouesn",
        _ => b"",
    };
    let verilog = language.id == "verilog";
    let types = language.capitalized_types || markup;
    if regex_flags.is_empty() && !(verilog || types) {
        // PowerShell 的 `$(` 和 Clojure 的 `#{` 归为关键字，对应的闭括号归为标点，两者都参与配对。
        let keyword_brackets = matches!(language.id, "powershell" | "clojure");
        scan(first, &mut |span, raw| {
            let raw = state.borrow_mut().doc_comment(&source[span.clone()], raw);
            let kind = match raw {
                L::String | L::Variable
                    if language.id == "sql" && source[span.clone()].starts_with(['"', '`']) =>
                {
                    Some(TokenKind::Property)
                }
                L::Variable => variable(language, source, &span),
                _ => language_color(language, &source[span.clone()], raw),
            };
            let brackets = kind.is_none() || (keyword_brackets && raw == L::Keyword);
            emit(span, kind, if brackets { 0 } else { NO_BRACKETS })
        });
        return;
    }
    let mut in_regex = false;
    let mut flags_start = usize::MAX;
    let mut through = 0;
    let jsx = matches!(grammar.name(), "jsx" | "tsx");
    let mut emit = |span: Range<usize>, kind, flags| span.end <= first || emit(span, kind, flags);
    scan(first, &mut |mut span, kind| {
        span.start = span.start.max(through);
        if span.is_empty() {
            return true;
        }
        // 正则字面量不跨行，遇到换行即恢复为代码。
        if in_regex && memchr::memchr(b'\n', &source.as_bytes()[span.clone()]).is_some() {
            in_regex = false;
        }
        let mut state = state.borrow_mut();
        let kind = state.doc_comment(&source[span.clone()], kind);
        let tint = if kind != L::Comment
            && language.id == "arkts"
            && source[span.clone()] == *"constructor"
        {
            Some(TokenKind::Keyword)
        } else if kind == L::Variable {
            let prefix = &source[..span.start];
            if jsx && state.jsx.in_tag() && (prefix.ends_with('<') || prefix.ends_with("</")) {
                Some(TokenKind::Variable)
            } else {
                variable(language, source, &span)
            }
        } else if jsx && kind == L::Property && state.jsx.in_tag() {
            Some(TokenKind::Attribute)
        } else if markup {
            state.markup.color(language, source, &span, kind)
        } else {
            language_color(language, &source[span.clone()], kind)
        };
        let mut jsx = jsx.then_some(&mut state.jsx);
        if span.start == flags_start && kind == L::Keyword {
            let count = source.as_bytes()[span.clone()]
                .iter()
                .take_while(|byte| regex_flags.contains(byte))
                .count();
            if count != 0 {
                let end = span.start + count;
                if !emit(span.start..end, tint, REGEX | NO_BRACKETS) {
                    return false;
                }
                span.start = end;
                if span.is_empty() {
                    return true;
                }
            }
        }
        if verilog && kind == L::Number {
            span.end = time_literal_end(source.as_bytes(), &span);
            through = span.end;
        }

        if !regex_flags.is_empty() && kind == L::Punctuation && tint.is_none() {
            // 普通除号属于运算符。JSX 标签中的斜线与尖括号同属一个标点范围。
            let bytes = &source.as_bytes()[span.clone()];
            let mut start = span.start;
            for i in memchr::memchr_iter(b'/', bytes) {
                if !in_regex
                    && (i.checked_sub(1).is_some_and(|before| bytes[before] == b'<')
                        || bytes.get(i + 1) == Some(&b'>'))
                {
                    continue;
                }
                let slash = span.start + i;
                let (end, flags) = if in_regex {
                    flags_start = slash + 1;
                    (slash + 1, REGEX | NO_BRACKETS)
                } else {
                    (slash, 0)
                };
                if !in_regex && let Some(jsx) = jsx.as_deref_mut() {
                    jsx.punctuation(source.as_bytes(), start..end);
                }
                if start < end && !emit(start..end, None, flags) {
                    return false;
                }
                start = end;
                in_regex = !in_regex;
            }
            if !in_regex && let Some(jsx) = jsx.as_deref_mut() {
                jsx.punctuation(source.as_bytes(), start..span.end);
            }
            return start == span.end
                || emit(
                    start..span.end,
                    None,
                    if in_regex { REGEX | NO_BRACKETS } else { 0 },
                );
        }
        if in_regex {
            return emit(span, tint, REGEX | NO_BRACKETS);
        }
        if kind == L::Operator
            && let Some(jsx) = jsx.as_deref_mut()
        {
            jsx.operator(&source.as_bytes()[span.clone()]);
        }
        if matches!(kind, L::Plain | L::Variable) {
            if kind == L::Plain && jsx.as_deref().is_some_and(jsx::Jsx::in_text) {
                return emit(span, None, NO_BRACKETS);
            }
            if (language.capitalized_types || state.markup.in_script()) && span.end > first {
                return capitalized(source, span, tint, &mut emit);
            }
        }
        emit(span, tint, if tint.is_some() { NO_BRACKETS } else { 0 })
    });
}

/// 在普通范围中按字节找出完整的标识符，保留两端的普通文字。
fn capitalized(
    source: &str,
    span: Range<usize>,
    tint: Option<TokenKind>,
    emit: &mut impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
) -> bool {
    let is_word =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'@') || !b.is_ascii();
    let bytes = source.as_bytes();
    let mut plain = span.start;
    let mut i = plain;
    while i < span.end {
        if !is_word(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < span.end && is_word(bytes[i]) {
            i += 1;
        }
        let word = &bytes[start..i];
        let eligible = match word[0] {
            b'A'..=b'Z' => {
                word.iter().any(u8::is_ascii_lowercase)
                    || (!word.is_ascii() && crate::lexer::capitalized(&source[start..i]))
            }
            0x80..=0xff => crate::lexer::capitalized(&source[start..i]),
            _ => false,
        };
        if eligible
            && !(start > 0 && is_word(bytes[start - 1]))
            && !bytes.get(i).is_some_and(|&b| is_word(b))
        {
            if (plain < start && !emit(plain..start, tint, 0))
                || !emit(start..i, Some(TokenKind::Type), 0)
            {
                return false;
            }
            plain = i;
        }
    }
    plain == span.end || emit(plain..span.end, tint, 0)
}

/// 将紧跟十进制数的 `SystemVerilog` 时间单位并入数字范围。
fn time_literal_end(source: &[u8], span: &Range<usize>) -> usize {
    let rest = &source[span.end..];
    let width = match rest {
        [b'm' | b'u' | b'n' | b'p' | b'f', b's', ..] => 2,
        [b's', ..] => 1,
        _ => return span.end,
    };
    if rest
        .get(width)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        || !source[span.clone()]
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'_'))
    {
        return span.end;
    }
    span.end + width
}

/// 只给有词法标记的变量和专用语法中的变量着色。
fn variable(language: &Language, source: &str, span: &Range<usize>) -> Option<TokenKind> {
    let token = &source[span.clone()];
    let prefix = &source[..span.start];
    if language.id == "julia" && token.starts_with('@') {
        return Some(TokenKind::Decorator);
    }
    if matches!(language.id, "arkts" | "cangjie") && token.starts_with('@') {
        return Some(TokenKind::Decorator);
    }
    (token.starts_with(['$', '@', '%', '&', '*'])
        || language.id == "rust" && prefix.ends_with("#[")
        || language.id == "batch" && token.starts_with('!')
        || language.id == "sparql" && token.starts_with('?')
        || matches!(
            language.id,
            "dockerfile"
                | "dotenv"
                | "fish"
                | "nix"
                | "nushell"
                | "perl"
                | "php"
                | "prolog"
                | "shell"
                | "typst"
        ))
    .then_some(TokenKind::Variable)
}

fn language_color(language: &Language, token: &str, kind: L) -> Option<TokenKind> {
    match (language.id, kind, token) {
        ("objective-c" | "objective-cpp", L::Keyword, token) if token.starts_with('@') => {
            Some(TokenKind::Decorator)
        }
        ("objective-c" | "objective-cpp", L::Type, "size_t") => Some(TokenKind::Builtin),
        _ => color(kind),
    }
}

pub(crate) fn color(kind: L) -> Option<TokenKind> {
    Some(match kind {
        L::Plain | L::Punctuation => return None,
        L::Operator => TokenKind::Operator,
        L::Keyword => TokenKind::Keyword,
        L::Type => TokenKind::Type,
        L::Constant => TokenKind::Builtin,
        L::Number => TokenKind::Number,
        L::String => TokenKind::String,
        L::Escape => TokenKind::Escape,
        L::Comment => TokenKind::Comment,
        L::Func => TokenKind::Function,
        L::Variable => TokenKind::Variable,
        L::Property => TokenKind::Property,
        L::Section => TokenKind::Heading,
        L::Inserted => TokenKind::Inserted,
        L::Deleted | L::Error => TokenKind::Deleted,
    })
}
