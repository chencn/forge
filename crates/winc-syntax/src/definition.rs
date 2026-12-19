//! 读取语言定义文件：一行一条指令，`#` 开始注释，正则写在 `/…/` 中，不需要双重转义。
//!
//! 顶格的行是指令，缩进的行属于上一条 `mode`、`fragment` 或 `keywords`。

use std::borrow::Borrow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

mod rules;

pub use rules::{
    KINDS, Mode, Program, Role, Rule, SKIP, TEXT, WORD, action, mode_flags, role, rule_flags,
};

/// 定义中的一条规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDef {
    /// 正则。
    pub regex: String,
    /// 类别名。
    pub kind: String,
    /// 动作与选项，按出现顺序。
    pub actions: Vec<String>,
    /// 出处（文件与行号），报错用。
    pub at: String,
}

/// 模式中的一项：规则，或展开的片段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// 一条规则。
    Rule(RuleDef),
    /// 片段的名字与出处。
    Fragment(String, String),
}

/// 一个模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeDef {
    /// 名字。
    pub name: String,
    /// 选项：`kind <类别>`、`eol-pop`、`until-delim`、`line`、`indent`。
    pub options: Vec<String>,
    /// 各项，按优先级从高到低。
    pub items: Vec<Item>,
    /// 出处。
    pub at: String,
}

/// 一条角色推断规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDef {
    /// 适用的类别。
    pub from: String,
    /// 条件：`after`、`before`、`capitalized`。
    pub cond: String,
    /// 条件中的文字。
    pub set: Vec<String>,
    /// 推断出的类别。
    pub to: String,
    /// 出处。
    pub at: String,
}

impl RoleDef {
    /// limn 定义支持的类型命名角色。
    pub fn is_capitalized_type(&self) -> bool {
        self.from == "word"
            && self.cond == "capitalized"
            && self.set.is_empty()
            && self.to == "type"
    }
}

/// 编辑用的元数据（不影响着色）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Editing {
    /// 名字中除字母、数字、`_` 之外的字符。
    pub name_chars: String,
    /// 名字前缀（`$x`）。
    pub name_sigils: String,
    /// 名字后缀（`x?`）。
    pub name_suffixes: String,
    /// 位于行末时回车多缩进一级的字符。
    pub indent_after: Option<String>,
    /// 是否在开始标签之后多缩进。
    pub tag_indent: bool,
    /// 缩进单位。
    pub indent_unit: Option<String>,
    /// 包围选区的其他字符。
    pub surround: String,
    /// `editor` 指令的各项。
    pub flags: Vec<String>,
    /// 引号前可用的字符串前缀。
    pub string_prefixes: Vec<String>,
    /// 长括号注释的前缀（`--[[`）。
    pub long_bracket_comments: Option<String>,
}

/// 一种语言的定义。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Def {
    /// 定义文件。
    pub file: PathBuf,
    /// id。
    pub id: String,
    /// 显示的名字。
    pub name: String,
    /// 继承的语言。
    pub extends: Option<String>,
    /// 继承指令的位置。
    pub extends_at: Option<String>,
    /// 扩展名。
    pub extensions: Vec<String>,
    /// 完整文件名。
    pub files: Vec<String>,
    /// 文件名开头。
    pub prefixes: Vec<String>,
    /// `#!` 解释器。
    pub interpreters: Vec<String>,
    /// 分析文档所用的 limn 规则函数。
    pub limn: Option<String>,
    /// 行注释符。
    pub line_comments: Vec<String>,
    /// 块注释的开头与结尾。
    pub block_comments: Vec<(String, String)>,
    /// 块注释是否可以嵌套。
    pub nested_comments: bool,
    /// 关键字是否不区分大小写。
    pub ignore_case: bool,
    /// 只用于文件第一行的模式。
    pub first_line: Option<String>,
    /// 编辑用的元数据：名字中的字符、前缀与后缀，回车多缩进的字符，缩进单位，包围选区的字符，
    /// 以及 `editor` 指令的各项（成对的引号、中文括号等）。
    pub editing: Editing,
    /// 关键字组：类别、文字，以及是否替换父语言中同类别的组。
    pub keywords: Vec<(String, Vec<String>, bool, String)>,
    /// 角色推断规则。
    pub roles: Vec<RoleDef>,
    /// 模式，第一个是起始模式。
    pub modes: Vec<ModeDef>,
    /// 本文件定义的片段。
    pub fragments: HashMap<String, Vec<Item>>,
}

/// 把一行切成词：`/…/` 是正则（只在缩进的规则行中），`"…"` 是字符串。其余按空白分隔。
/// `#` 开始的词及其后是注释。
pub fn words(line: &str, regex: bool, at: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' {
            break;
        }
        if (c == '/' && regex) || c == '"' {
            let mut s = String::from(c);
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                let d = chars[i];
                if d == '\\' && i + 1 < chars.len() {
                    // `\/` 在正则中、`\"` 在字符串中表示字面的定界符。正则中其余转义原样保留。
                    let next = chars[i + 1];
                    if next == c || (c == '"' && next == '\\') {
                        s.push(next);
                    } else {
                        s.push('\\');
                        s.push(next);
                    }
                    i += 2;
                    continue;
                }
                i += 1;
                if d == c {
                    closed = true;
                    break;
                }
                s.push(d);
            }
            if !closed {
                return Err(format!("{at}: missing closing {c}"));
            }
            out.push(s);
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        out.push(chars[start..i].iter().collect());
    }
    Ok(out)
}

/// 读取一个定义文件。
pub fn parse(path: &Path) -> Result<Def, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}:1: {e}", path.display()))?;
    parse_text(path, &text)
}

/// 读取定义文本，`path` 只用于报错与记录出处。
pub fn parse_text(path: &Path, text: &str) -> Result<Def, String> {
    let name = path.display();
    let mut def = Def {
        file: path.to_owned(),
        ..Def::default()
    };
    /// 缩进的行归属的块。
    enum Block {
        None,
        Mode(usize),
        Fragment(String),
        Keywords(usize),
    }
    let mut block = Block::None;
    for (n, raw) in text.lines().enumerate() {
        let at = format!("{name}:{}", n + 1);
        let indented = raw.starts_with([' ', '\t']);
        let w = words(raw, indented, &at)?;
        if w.is_empty() {
            continue;
        }
        if indented {
            match &block {
                Block::Keywords(k) => def.keywords[*k].1.extend(w),
                Block::Mode(m) => {
                    let item = item(&w, &at)?;
                    def.modes[*m].items.push(item);
                }
                Block::Fragment(f) => {
                    let item = item(&w, &at)?;
                    def.fragments.entry(f.clone()).or_default().push(item);
                }
                Block::None => return Err(format!("{at}: indented line outside a block")),
            }
            continue;
        }
        // 顶格指令中的 `"…"` 只用于写含 `#` 或空白的值，取值时去掉引号标记。
        let rest: Vec<String> = w[1..]
            .iter()
            .map(|x| x.strip_prefix('"').unwrap_or(x).to_owned())
            .collect();
        let rest = rest.as_slice();
        let one = || {
            rest.first()
                .cloned()
                .ok_or_else(|| format!("{at}: `{}` needs a value", w[0]))
        };
        block = Block::None;
        match w[0].as_str() {
            "language" => def.id = one()?,
            "name" => def.name = rest.join(" "),
            "limn" => def.limn = Some(one()?),
            "extends" => {
                def.extends = Some(one()?);
                def.extends_at = Some(at.clone());
            }
            "extensions" => def.extensions.extend(rest.iter().cloned()),
            "files" => def.files.extend(rest.iter().cloned()),
            "prefixes" => def.prefixes.extend(rest.iter().cloned()),
            "interpreters" => def.interpreters.extend(rest.iter().cloned()),
            // 兼容已有定义中的表类型指令。匹配方式由词法引擎决定。
            "table" => match one()?.as_str() {
                "dense" | "sparse" => {}
                other => return Err(format!("{at}: unknown table kind `{other}`")),
            },
            "ignore-case" => def.ignore_case = true,
            "first-line" => def.first_line = Some(one()?),
            "name-chars" => def.editing.name_chars = one()?,
            "name-sigils" => def.editing.name_sigils = one()?,
            "name-suffixes" => def.editing.name_suffixes = one()?,
            "indent-after" => def.editing.indent_after = Some(one()?),
            "tag-indent" => def.editing.tag_indent = true,
            "indent-unit" => def.editing.indent_unit = Some(one()?),
            "surround" => def.editing.surround = one()?,
            "editor" => def.editing.flags.extend(rest.iter().cloned()),
            "string-prefixes" => {
                // 前缀是 ASCII 字母开头的字母和数字（`u8`），与编辑器判断引号前的单词一致。
                let valid = |prefix: &String| {
                    prefix.starts_with(|c: char| c.is_ascii_alphabetic())
                        && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
                };
                if rest.is_empty() || !rest.iter().all(valid) {
                    return Err(format!(
                        "{at}: expected prefixes of ASCII letters and digits"
                    ));
                }
                def.editing.string_prefixes.extend(rest.iter().cloned());
            }
            "long-bracket-comments" => def.editing.long_bracket_comments = Some(one()?),
            "comment" => match rest {
                [kind, open] if kind == "line" => def.line_comments.push(open.clone()),
                [kind, open, close, more @ ..] if kind == "block" => {
                    def.block_comments.push((open.clone(), close.clone()));
                    def.nested_comments |= more.iter().any(|m| m == "nested");
                }
                _ => {
                    return Err(format!(
                        "{at}: expected `comment line X` or `comment block A B`"
                    ));
                }
            },
            "keywords" => {
                let replace = rest.get(1).is_some_and(|r| r == "replace");
                let words = rest[1 + usize::from(replace)..].to_vec();
                def.keywords.push((one()?, words, replace, at.clone()));
                block = Block::Keywords(def.keywords.len() - 1);
            }
            "role" => def.roles.push(role(rest, &at)?),
            "mode" => {
                def.modes.push(ModeDef {
                    name: one()?,
                    options: rest[1..].to_vec(),
                    items: Vec::new(),
                    at: at.clone(),
                });
                block = Block::Mode(def.modes.len() - 1);
            }
            "fragment" => {
                let f = one()?;
                def.fragments.insert(f.clone(), Vec::new());
                block = Block::Fragment(f);
            }
            other => return Err(format!("{at}: unknown directive `{other}`")),
        }
    }
    if def.limn.is_some()
        && (def.extends.is_some()
            || !def.modes.is_empty()
            || !def.keywords.is_empty()
            || def.roles.iter().any(|role| !role.is_capitalized_type())
            || !def.fragments.is_empty())
    {
        return Err(format!(
            "{}:1: limn cannot be combined with custom rules",
            path.display()
        ));
    }
    Ok(def)
}

/// 读取模式或片段中的一项。
fn item(w: &[String], at: &str) -> Result<Item, String> {
    if let Some(name) = w[0].strip_prefix('@') {
        return Ok(Item::Fragment(name.to_owned(), at.to_owned()));
    }
    let Some(regex) = w[0].strip_prefix('/') else {
        return Err(format!("{at}: a rule starts with /regex/ or @fragment"));
    };
    let kind = w
        .get(1)
        .cloned()
        .ok_or_else(|| format!("{at}: a rule needs a kind after the regex"))?;
    Ok(Item::Rule(RuleDef {
        regex: regex.to_owned(),
        kind,
        actions: w[2..].to_vec(),
        at: at.to_owned(),
    }))
}

/// 读取 `role <类别> <条件> <文字…> -> <类别>`。
fn role(w: &[String], at: &str) -> Result<RoleDef, String> {
    let arrow = w
        .iter()
        .position(|x| x == "->")
        .ok_or_else(|| format!("{at}: a role needs `-> kind`"))?;
    if arrow < 2 || arrow + 1 >= w.len() {
        return Err(format!(
            "{at}: expected `role <kind> <after|before|capitalized> … -> <kind>`"
        ));
    }
    Ok(RoleDef {
        from: w[0].clone(),
        cond: w[1].clone(),
        set: w[2..arrow].to_vec(),
        to: w[arrow + 1].clone(),
        at: at.to_owned(),
    })
}

/// 处理 `extends`：先取父语言的全部内容，再加上本语言的。
///
/// 同名模式中本语言的规则排在父语言之前。关键字组与角色规则追加，片段可以覆盖。
///
/// # Errors
///
/// 父语言缺失、继承成环或超过深度上限时返回位置和原因。
pub fn resolve(def: &Def, all: &HashMap<String, impl Borrow<Def>>) -> Result<Def, String> {
    resolve_at(def, all, &mut Vec::new(), true)
}

pub(crate) fn resolve_metadata(
    def: &Def,
    all: &HashMap<String, impl Borrow<Def>>,
) -> Result<Def, String> {
    resolve_at(def, all, &mut Vec::new(), false)
}

fn resolve_at<'a>(
    def: &'a Def,
    all: &'a HashMap<String, impl Borrow<Def>>,
    ancestors: &mut Vec<&'a str>,
    rules: bool,
) -> Result<Def, String> {
    let Some(parent) = &def.extends else {
        return Ok(if rules {
            def.clone()
        } else {
            Def {
                file: def.file.clone(),
                id: def.id.clone(),
                name: def.name.clone(),
                extensions: def.extensions.clone(),
                files: def.files.clone(),
                prefixes: def.prefixes.clone(),
                interpreters: def.interpreters.clone(),
                line_comments: def.line_comments.clone(),
                block_comments: def.block_comments.clone(),
                nested_comments: def.nested_comments,
                ignore_case: def.ignore_case,
                first_line: def.first_line.clone(),
                editing: def.editing.clone(),
                ..Def::default()
            }
        });
    };
    let at = def.extends_at.as_deref().unwrap_or(&def.id);
    ancestors.push(&def.id);
    if ancestors.contains(&parent.as_str()) {
        return Err(format!("{at}: cycle in `extends`"));
    }
    if ancestors.len() > 5 {
        return Err(format!("{at}: `extends` nests too deeply"));
    }
    let parent = all
        .get(parent)
        .map(Borrow::borrow)
        .filter(|parent| parent.limn.is_none())
        .ok_or_else(|| format!("{at}: unknown runtime language `{parent}` in `extends`"))?;
    let mut out = resolve_at(parent, all, ancestors, rules)?;
    out.file = def.file.clone();
    out.id = def.id.clone();
    out.extends = None;
    if !def.name.is_empty() {
        out.name = def.name.clone();
    }
    out.extensions = def.extensions.clone();
    out.files = def.files.clone();
    out.prefixes = def.prefixes.clone();
    out.interpreters = def.interpreters.clone();
    if def.first_line.is_some() {
        out.first_line = def.first_line.clone();
    }
    inherit_metadata(&mut out, def);
    if !rules {
        return Ok(out);
    }
    for (kind, _, replace, _) in &def.keywords {
        if *replace {
            out.keywords.retain(|(k, ..)| k != kind);
        }
    }
    out.keywords.extend(def.keywords.iter().cloned());
    let mut roles = def.roles.clone();
    roles.extend(out.roles);
    out.roles = roles;
    out.fragments.extend(def.fragments.clone());
    for mode in &def.modes {
        match out.modes.iter_mut().find(|m| m.name == mode.name) {
            Some(m) => {
                let mut items = mode.items.clone();
                items.append(&mut m.items);
                m.items = items;
                if !mode.options.is_empty() {
                    m.options = mode.options.clone();
                }
            }
            None => out.modes.push(mode.clone()),
        }
    }
    Ok(out)
}

/// 本语言写出的注释符与编辑元数据替换继承来的，没有写出的沿用父语言的。
fn inherit_metadata(out: &mut Def, def: &Def) {
    out.ignore_case |= def.ignore_case;
    if !def.line_comments.is_empty() {
        out.line_comments = def.line_comments.clone();
    }
    if !def.block_comments.is_empty() {
        out.block_comments = def.block_comments.clone();
        out.nested_comments = def.nested_comments;
    }
    let (to, from) = (&mut out.editing, &def.editing);
    for (to, from) in [
        (&mut to.name_chars, &from.name_chars),
        (&mut to.name_sigils, &from.name_sigils),
        (&mut to.name_suffixes, &from.name_suffixes),
        (&mut to.surround, &from.surround),
    ] {
        if !from.is_empty() {
            to.clone_from(from);
        }
    }
    for (to, from) in [
        (&mut to.indent_after, &from.indent_after),
        (&mut to.indent_unit, &from.indent_unit),
        (&mut to.long_bracket_comments, &from.long_bracket_comments),
    ] {
        if from.is_some() {
            to.clone_from(from);
        }
    }
    to.tag_indent |= from.tag_indent;
    if !from.flags.is_empty() {
        to.flags.clone_from(&from.flags);
    }
    if !from.string_prefixes.is_empty() {
        to.string_prefixes.clone_from(&from.string_prefixes);
    }
}
