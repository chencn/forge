//! 展开定义中的片段、模式与规则，检查引用与词法选项。

use std::collections::HashMap;

use super::{Def, Item, ModeDef, RuleDef};
use crate::TokenKind;

/// 规则的类别：前三项是引擎内部使用的类别，其余与 [`TokenKind`] 一一对应。
pub const KINDS: &[(&str, Option<TokenKind>)] = &[
    ("text", Some(TokenKind::Text)),
    ("skip", Some(TokenKind::Text)),
    ("word", None),
    ("keyword", Some(TokenKind::Keyword)),
    ("builtin", Some(TokenKind::Builtin)),
    ("type", Some(TokenKind::Type)),
    ("string", Some(TokenKind::String)),
    ("escape", Some(TokenKind::Escape)),
    ("number", Some(TokenKind::Number)),
    ("comment", Some(TokenKind::Comment)),
    ("function", Some(TokenKind::Function)),
    ("macro", Some(TokenKind::Macro)),
    ("decorator", Some(TokenKind::Decorator)),
    ("property", Some(TokenKind::Property)),
    ("variable", Some(TokenKind::Variable)),
    ("parameter", Some(TokenKind::Parameter)),
    ("constant", Some(TokenKind::Constant)),
    ("namespace", Some(TokenKind::Namespace)),
    ("operator", Some(TokenKind::Operator)),
    ("tag", Some(TokenKind::Tag)),
    ("attribute", Some(TokenKind::Attribute)),
    ("heading", Some(TokenKind::Heading)),
    ("emphasis", Some(TokenKind::Emphasis)),
    ("strong", Some(TokenKind::Strong)),
    ("link", Some(TokenKind::Link)),
    ("inserted", Some(TokenKind::Inserted)),
    ("deleted", Some(TokenKind::Deleted)),
    ("warning", Some(TokenKind::Warning)),
    ("separator", Some(TokenKind::Separator)),
    ("interpolation", Some(TokenKind::Interpolation)),
];
/// 普通文本。
pub const TEXT: u8 = 0;
/// 空白：按普通文本绘制，不算作有意义的 token（不影响「前一个 token」）。
pub const SKIP: u8 = 1;
/// 标识符：按关键字表分类，不是关键字时交给角色推断。
pub const WORD: u8 = 2;

/// 规则匹配后的动作。
pub mod action {
    /// 不改变模式。
    pub const NONE: u8 = 0;
    /// 进入 `arg` 指定的模式。
    pub const PUSH: u8 = 1;
    /// 回到上一层模式。
    pub const POP: u8 = 2;
    /// 把当前模式换成 `arg` 指定的模式。
    pub const SWITCH: u8 = 3;
    /// 当前模式的括号计数加一。
    pub const OPEN: u8 = 4;
    /// 括号计数减一。计数为零时回到上一层模式。
    pub const CLOSE: u8 = 5;
    /// 嵌入 `arg` 指定的语言，直到遇到定界符。
    pub const EMBED: u8 = 6;
    /// 嵌入匹配文字中信息字符串指明的语言，直到遇到定界符。
    pub const EMBED_INFO: u8 = 7;
}

/// 规则的标志位。
pub mod rule_flags {
    /// 匹配的 token 算作值（其后的 `/` 是除号）。
    pub const VALUE: u8 = 1;
    /// 匹配的 token 不算作值。
    pub const NOT_VALUE: u8 = 2;
    /// 定界符取匹配文字开头同一字符的连续部分（代码块的围栏）。
    pub const DELIM_RUN: u8 = 4;
    /// 定界符只在独占一行时结束（here 文档、代码块）。
    pub const DELIM_LINE: u8 = 8;
    /// 匹配开头的空格与制表符按普通文本着色（缩进的列表标记）。
    pub const LEAD_SPACE: u8 = 16;
    /// 进入的模式从下一行开始生效（here 文档的内容从开始标记的下一行起）。
    pub const NEXT_LINE: u8 = 32;
}

/// 模式的标志位。
pub mod mode_flags {
    /// 行尾自动回到上一层模式。
    pub const EOL_POP: u8 = 1;
    /// 内容一直延续到动态定界符为止。
    pub const UNTIL_DELIM: u8 = 2;
    /// 定界符只在独占一行时结束。
    pub const DELIM_LINE: u8 = 4;
    /// 结束行可以缩进。
    pub const DELIM_INDENT: u8 = 8;
    /// 没有规则匹配时不消耗字符，回到上一层模式继续分析（表达式结束）。
    pub const FALLTHROUGH: u8 = 16;
    /// 结束行以定界符开头、之后不是名字字符即可。
    pub const DELIM_PREFIX: u8 = 32;
}

/// 角色推断的条件。
pub mod role {
    /// 前一个有意义的 token 的文字在集合中。
    pub const AFTER: u8 = 0;
    /// 后一个有意义的 token 的文字以集合中的某一项开头。
    pub const BEFORE: u8 = 1;
    /// 首字母是大写字母。
    pub const CAPITALIZED: u8 = 2;
}

fn kind(name: &str, at: &str) -> Result<u8, String> {
    KINDS
        .iter()
        .position(|k| k.0 == name)
        .map(|i| i as u8)
        .ok_or_else(|| {
            let all: Vec<&str> = KINDS.iter().map(|k| k.0).collect();
            format!("{at}: unknown kind `{name}` (one of {})", all.join(", "))
        })
}

/// 去掉字符串开头的引号标记。
fn unquote(s: &str) -> &str {
    s.strip_prefix('"').unwrap_or(s)
}

/// 匹配后的类别和模式动作。
#[derive(Debug)]
pub struct Rule {
    /// 类别。
    pub kind: u8,
    /// 动作。
    pub action: u8,
    /// 动作参数（模式下标）。
    pub arg: u16,
    /// 标志。
    pub flags: u8,
    /// 定界符的去除字符集。
    pub trim: String,
    /// 定界符模板。
    pub template: String,
    /// 嵌入的语言。
    pub target: String,
    /// 匹配末尾不属于本 token 的字节数。
    pub ahead: u8,
    /// 匹配开头按普通文本着色的字节数。
    pub lead: u8,
    /// 按普通文本着色的前文的正则。
    pub lead_re: Option<String>,
    /// 不消耗的后文的正则。
    pub ahead_re: Option<String>,
    /// 规则本身的正则与出处（有前文或后文时单独编译）。
    pub body: (String, String),
    /// 仅在前一个 token 是值（`Some(true)`）或不是值（`Some(false)`）时使用。
    pub when: Option<bool>,
    /// 类别为 `word` 时，不是关键字的标识符的类别。
    pub fallback: u8,
}

/// 展开模式中的片段。
fn expand(
    items: &[Item],
    def: &Def,
    shared: &HashMap<String, impl AsRef<[Item]>>,
    depth: usize,
    out: &mut Vec<RuleDef>,
) -> Result<(), String> {
    for item in items {
        match item {
            Item::Rule(r) => {
                if out.len() >= MAX_RULES {
                    return Err(format!("{}: too many expanded rules", r.at));
                }
                out.push(r.clone());
            }
            Item::Fragment(name, at) => {
                if depth > 8 {
                    return Err(format!("{at}: fragments nest too deeply"));
                }
                let f = def
                    .fragments
                    .get(name)
                    .map(Vec::as_slice)
                    .or_else(|| shared.get(name).map(AsRef::as_ref))
                    .ok_or_else(|| format!("{at}: unknown fragment `@{name}`"))?;
                expand(f, def, shared, depth + 1, out)?;
            }
        }
    }
    Ok(())
}

/// 检查 `base` 引用的模式存在且没有循环，层数不超过 8。
fn check_bases(def: &Def, names: &HashMap<&str, u16>) -> Result<(), String> {
    let base_of = |m: &ModeDef| {
        let at = m.options.iter().position(|o| o == "base")?;
        m.options
            .get(at + 1)
            .and_then(|b| names.get(b.as_str()))
            .copied()
    };
    for mode in &def.modes {
        let mut next = base_of(mode);
        for _ in 0..8 {
            let Some(b) = next else {
                break;
            };
            next = base_of(&def.modes[usize::from(b)]);
        }
        if next.is_some() {
            return Err(format!(
                "{}: `base` modes form a cycle or nest too deeply",
                mode.at
            ));
        }
    }
    Ok(())
}

/// 编译一条规则的动作与选项。
fn rule(r: &RuleDef, names: &HashMap<&str, u16>) -> Result<Rule, String> {
    let mut out = Rule {
        kind: kind(&r.kind, &r.at)?,
        action: action::NONE,
        arg: 0,
        flags: 0,
        trim: String::new(),
        template: String::new(),
        target: String::new(),
        ahead: 0,
        lead: 0,
        lead_re: None,
        ahead_re: None,
        body: (r.regex.clone(), r.at.clone()),
        when: None,
        fallback: WORD,
    };
    let mut it = r.actions.iter();
    let mode = |name: Option<&String>| -> Result<u16, String> {
        let name = name.ok_or_else(|| format!("{}: expected a mode name", r.at))?;
        names
            .get(name.as_str())
            .copied()
            .ok_or_else(|| format!("{}: unknown mode `{name}`", r.at))
    };
    let set_action = |out: &mut Rule, a: u8| -> Result<(), String> {
        if out.action != action::NONE {
            return Err(format!(
                "{}: a rule has at most one of push/pop/switch/open/close/embed",
                r.at
            ));
        }
        out.action = a;
        Ok(())
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "push" => {
                set_action(&mut out, action::PUSH)?;
                out.arg = mode(it.next())?;
            }
            "switch" => {
                set_action(&mut out, action::SWITCH)?;
                out.arg = mode(it.next())?;
            }
            "pop" => set_action(&mut out, action::POP)?,
            "open" => set_action(&mut out, action::OPEN)?,
            "close" => set_action(&mut out, action::CLOSE)?,
            "embed" => {
                set_action(&mut out, action::EMBED)?;
                out.target = it
                    .next()
                    .ok_or_else(|| format!("{}: `embed` needs a language id", r.at))?
                    .clone();
            }
            "embed-info" => set_action(&mut out, action::EMBED_INFO)?,
            "value" => out.flags |= rule_flags::VALUE,
            "not-value" => out.flags |= rule_flags::NOT_VALUE,
            "if-value" => out.when = Some(true),
            "if-not-value" => out.when = Some(false),
            "delim-line" => out.flags |= rule_flags::DELIM_LINE,
            "lead-space" => out.flags |= rule_flags::LEAD_SPACE,
            "next-line" => out.flags |= rule_flags::NEXT_LINE,
            "lead" => match it.next() {
                Some(re) if re.starts_with('/') => out.lead_re = Some(re[1..].to_owned()),
                n => {
                    let n = n.and_then(|n| n.parse().ok());
                    out.lead =
                        n.ok_or_else(|| format!("{}: `lead` needs a byte count or /regex/", r.at))?;
                }
            },
            "ahead" => match it.next() {
                Some(re) if re.starts_with('/') => out.ahead_re = Some(re[1..].to_owned()),
                n => {
                    let n = n.and_then(|n| n.parse().ok());
                    out.ahead = n.ok_or_else(|| {
                        format!("{}: `ahead` needs a byte count or /regex/", r.at)
                    })?;
                }
            },
            "delim" => {
                let trim = it
                    .next()
                    .ok_or_else(|| format!("{}: `delim` needs \"trim\" \"template\"", r.at))?;
                let template = it
                    .next()
                    .ok_or_else(|| format!("{}: `delim` needs \"trim\" \"template\"", r.at))?;
                out.trim = unquote(trim).to_owned();
                out.template = unquote(template).to_owned();
            }
            "else" => {
                let k = it
                    .next()
                    .ok_or_else(|| format!("{}: `else` needs a kind", r.at))?;
                if out.kind != WORD {
                    return Err(format!("{}: `else` applies only to `word` rules", r.at));
                }
                out.fallback = kind(k, &r.at)?;
            }
            "delim-run" => {
                out.flags |= rule_flags::DELIM_RUN;
                out.template = "$".to_owned();
            }
            other => return Err(format!("{}: unknown action `{other}`", r.at)),
        }
    }
    Ok(out)
}

/// 展开后的模式累计允许的规则数。
const MAX_RULES: usize = 512;

/// 已解析选项与规则的一种模式。
#[derive(Debug)]
pub struct Mode {
    /// 未匹配文字的类别。
    pub kind: u8,
    /// 独占一行的闭合定界符类别。
    pub close: u8,
    /// 模式选项。
    pub flags: u8,
    /// 本模式规则不匹配时尝试的模式。
    pub base: Option<u16>,
    /// 按优先级排列的规则。
    pub rules: Vec<Rule>,
    /// 定义位置。
    pub at: String,
}

/// 一条角色推断规则。
#[derive(Debug)]
pub struct Role {
    /// 原类别。
    pub from: u8,
    /// 条件。
    pub condition: u8,
    /// 条件中的文字。
    pub words: Vec<String>,
    /// 目标类别。
    pub to: u8,
}

/// 完成语义检查的词法规则。
#[derive(Debug)]
pub struct Program {
    /// 模式表，第一项是起始模式。
    pub modes: Vec<Mode>,
    /// 仅在文件开头使用的模式。
    pub first_line: Option<u16>,
    /// 关键字及其类别。
    pub keywords: HashMap<String, u8>,
    /// 角色推断规则。
    pub roles: Vec<Role>,
    /// 关键字是否忽略 ASCII 大小写。
    pub ignore_case: bool,
}

impl Program {
    /// 检查模式、关键字与角色定义并展开片段。
    ///
    /// # Errors
    ///
    /// 规则、引用或展开后的数量不合法时返回位置和原因。
    pub fn from_definition(
        def: &Def,
        shared: &HashMap<String, impl AsRef<[Item]>>,
    ) -> Result<Self, String> {
        let at = format!("{}:1", def.file.display());
        if def.modes.is_empty() {
            return Err(format!("{at}: a language needs at least one mode"));
        }
        if def.modes.len() > 128 {
            return Err(format!("{at}: a language can have at most 128 modes"));
        }
        let mut names = HashMap::new();
        for (index, mode) in def.modes.iter().enumerate() {
            if names.insert(mode.name.as_str(), index as u16).is_some() {
                return Err(format!("{}: duplicate mode `{}`", mode.at, mode.name));
            }
        }
        check_bases(def, &names)?;
        let first_line = def
            .first_line
            .as_deref()
            .map(|name| {
                names
                    .get(name)
                    .copied()
                    .ok_or_else(|| format!("{at}: unknown first-line mode `{name}`"))
            })
            .transpose()?;
        let mut modes = Vec::new();
        let mut remaining = MAX_RULES;
        for mode in &def.modes {
            let mut items = Vec::new();
            expand(&mode.items, def, shared, 0, &mut items)?;
            remaining = remaining
                .checked_sub(items.len())
                .ok_or_else(|| format!("{}: too many expanded rules", mode.at))?;
            let rules = items
                .iter()
                .map(|item| rule(item, &names))
                .collect::<Result<Vec<_>, _>>()?;
            modes.push(build_mode(mode, rules, &names)?);
        }
        let mut keywords = HashMap::new();
        for (category, words, _, at) in &def.keywords {
            let kind = kind(category, at)?;
            for word in words {
                let word = if def.ignore_case {
                    word.to_ascii_lowercase()
                } else {
                    word.clone()
                };
                keywords.entry(word).or_insert(kind);
            }
        }
        let roles = def
            .roles
            .iter()
            .map(|r| {
                let condition = match r.cond.as_str() {
                    "after" => role::AFTER,
                    "before" => role::BEFORE,
                    "capitalized" => role::CAPITALIZED,
                    other => return Err(format!("{}: unknown role condition `{other}`", r.at)),
                };
                Ok(Role {
                    from: kind(&r.from, &r.at)?,
                    condition,
                    words: r.set.iter().map(|s| unquote(s).to_owned()).collect(),
                    to: kind(&r.to, &r.at)?,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            modes,
            first_line,
            keywords,
            roles,
            ignore_case: def.ignore_case,
        })
    }
}

fn build_mode(
    mode: &ModeDef,
    rules: Vec<Rule>,
    names: &HashMap<&str, u16>,
) -> Result<Mode, String> {
    let mut flags = 0;
    let mut mode_kind = TEXT;
    let mut base = None;
    let mut close = None;
    let mut options = mode.options.iter();
    while let Some(option) = options.next() {
        let value = |value: Option<&String>| {
            value
                .cloned()
                .ok_or_else(|| format!("{}: `{option}` needs a value", mode.at))
        };
        match option.as_str() {
            "kind" => mode_kind = kind(&value(options.next())?, &mode.at)?,
            "close" => close = Some(kind(&value(options.next())?, &mode.at)?),
            "base" => {
                let name = value(options.next())?;
                base = Some(
                    *names
                        .get(name.as_str())
                        .ok_or_else(|| format!("{}: unknown base mode `{name}`", mode.at))?,
                );
            }
            "eol-pop" => flags |= mode_flags::EOL_POP,
            "until-delim" => flags |= mode_flags::UNTIL_DELIM,
            "line" => flags |= mode_flags::DELIM_LINE,
            "indent" => flags |= mode_flags::DELIM_INDENT,
            "fallthrough" => flags |= mode_flags::FALLTHROUGH,
            "prefix" => flags |= mode_flags::DELIM_PREFIX,
            other => return Err(format!("{}: unknown mode option `{other}`", mode.at)),
        }
    }
    if rules.is_empty() && base.is_none() && flags & mode_flags::UNTIL_DELIM == 0 {
        return Err(format!("{}: a mode needs at least one rule", mode.at));
    }
    Ok(Mode {
        kind: mode_kind,
        close: close.unwrap_or(mode_kind),
        flags,
        base,
        rules,
        at: mode.at.clone(),
    })
}
