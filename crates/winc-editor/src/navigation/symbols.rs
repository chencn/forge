//! 提取文件中的符号，供「转到符号」（或在快速打开中输入 `@`）和侧栏底部的大纲使用。
//!
//! 与 [`crate::navigation::definition`] 相同，本模块逐行用正则识别常见写法，不接入语言服务器。
//! 识别的符号包括函数、方法、类型、模块、顶层的常量和变量、Markdown 标题、配置文件的小节。
//!
//! 符号的归属按缩进（Markdown 为标题级别）判断：位于其前、层级更浅且距离最近的类型、函数、
//! 模块或标题是它的上级；直接位于类型或模块之下的函数记为方法。层级记在 [`Symbol::depth`]，
//! 两个列表据此缩进或排成树。

use std::sync::LazyLock;

use regex::Regex;
use ropey::Rope;
use winc_i18n::t;
use winc_syntax::Language;

/// 符号的种类，决定列表中显示的图标和种类名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// 函数。
    Function,
    /// 类型的方法（按缩进判定归属；Go 按接收者类型判定）。
    Method,
    /// 类型、结构体、接口等。
    Type,
    /// 模块、命名空间。
    Module,
    /// 顶层的常量或变量。
    Variable,
    /// Markdown 标题。
    Heading,
    /// 配置文件的小节。
    Section,
}

impl SymbolKind {
    /// 返回列表中显示的种类名（「函数」「方法」等）。
    pub fn label(self) -> &'static str {
        match self {
            SymbolKind::Function => t!("editor-symbol-function"),
            SymbolKind::Method => t!("editor-symbol-method"),
            SymbolKind::Type => t!("editor-symbol-type"),
            SymbolKind::Module => t!("editor-symbol-module"),
            SymbolKind::Variable => t!("editor-symbol-variable"),
            SymbolKind::Heading => t!("editor-symbol-heading"),
            SymbolKind::Section => t!("editor-symbol-section"),
        }
    }

    /// 是否可以作为后续符号的上级。
    fn contains(self) -> bool {
        matches!(
            self,
            SymbolKind::Function
                | SymbolKind::Method
                | SymbolKind::Type
                | SymbolKind::Module
                | SymbolKind::Heading
        )
    }
}

/// 文件里的一个符号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// 符号名。
    pub name: String,
    /// 符号种类。
    pub kind: SymbolKind,
    /// 所在行号（从 0 起）。
    pub line: usize,
    /// 名字在所在行内的列号（字符偏移，从 0 起）。
    pub col: usize,
    /// 上级符号的名字；没有上级时为 `None`。
    pub container: Option<String>,
    /// 嵌套层级：没有上级时为 0，每多一层上级加 1。
    ///
    /// 按缩进（Markdown 为标题级别）判定；行内写明上级的写法（Go 方法的接收者类型）不计入。
    pub depth: usize,
    /// Markdown 标题的级别（行首 `#` 的个数，1 到 6）；其他符号为 0。
    pub heading: u8,
}

/// 标识符的正则：字母、数字、下划线、`$`，不以数字开头。
///
/// 下面各条正则中的 `IDENT` 先替换为这段正则，[`regex`] 负责替换。
const IDENT: &str = r"[\w$--\d][\w$]*";

/// 编译 `pattern`，其中的 `ANNOTATIONS`、`IDENT` 先替换为 [`ANNOTATIONS`]、[`IDENT`] 的正则。
fn regex(pattern: &str) -> Regex {
    let pattern = pattern.replace("ANNOTATIONS", ANNOTATIONS);
    Regex::new(&pattern.replace("IDENT", IDENT)).expect("符号的正则写错了")
}

/// 写在声明同一行、位于声明之前的注解或装饰器：`@Name`、`@Name(参数)`，可以连写多个。
const ANNOTATIONS: &str = r"(?:@IDENT(?:\.IDENT)*(?:\([^()]*\))?\s+)*";

/// 声明语句：关键字（`fn`、`def`、`class`、`struct` 等）后跟名字，关键字前可以有注解和修饰词。
static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"^\s*ANNOTATIONS(?:(?:pub(?:\s*\([^)]*\))?|export|default|declare|abstract|final|sealed|open|data|inline|value|private|public|protected|internal|static|async|unsafe|extern(?:\s+"[^"]*")?|const|override|suspend|partial|enum|annotation|companion|mut|redef|foreign)\s+)*(?P<kw>fn|def|func|function\*?|fun|class|struct|enum|trait|interface|type|union|mod|module|namespace|protocol|extension|object|record|macro_rules!)\s+(?:<[^>]*>\s*)?(?:IDENT\.)*(?P<name>IDENT)"#,
    )
});

/// Go 的方法：`func (s *Server) Name(`。
static GO_METHOD: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^func\s*\(\s*(?:IDENT\s+)?\*?\s*(?P<recv>IDENT)(?:\[[^\]]*\])?\s*\)\s*(?P<name>IDENT)")
});

/// Rust 的 `impl Trait for Type`、`impl<T> Type<T>`：符号名取 `impl`（及其泛型参数）之后、
/// `where` 或 `{` 之前的部分。
static RUST_IMPL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^\s*(?:unsafe\s+)?impl\b\s*(?:<[^{]*?>)?\s*(?P<name>[^{;<\s][^{;]*?)\s*(?:\bwhere\b.*|\{.*)?$",
    )
});

/// JS、TS 中以函数或箭头函数赋值的声明：`const run = async (a) => …`、`export let f = function`。
static ARROW: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^\s*(?:export\s+)?(?:const|let|var)\s+(?P<name>IDENT)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^()]*\)\s*(?::[^=]+)?=>|IDENT\s*=>)",
    )
});

/// 类中的方法（JS、TS、Java、C++ 等）：带缩进的 `name(a, b) {`，名字前可以有修饰词和返回类型。
///
/// 参数中不能出现引号，以排除 `it("works", function () {` 这类调用。
static METHOD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"^\s+ANNOTATIONS(?:(?:public|private|protected|static|async|override|abstract|final|synchronized|virtual|internal|open|readonly|get|set)\s+)*(?:[\w<>\[\],.?*&:]+\s+)?(?P<name>IDENT)\s*(?:<[^>]*>)?\s*\([^;()"'`]*\)\s*(?::\s*[^{;=]+)?(?:throws\s+[\w., ]+)?(?:const\s*)?\{\s*$"#,
    )
});

/// 带缩进的 C++ 函数开头：可选的 `[[属性]]`、返回类型（可含空格，例如模板实参之间），其后是
/// 名字和左括号。构造函数和析构函数没有返回类型，名字可以带 `~`。
static C_MEMBER_START: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^\s+(?:\[\[[^\]]*\]\]\s*)*(?P<head>[A-Za-z_][\w:<>,*&\s]*[\s*&])?(?P<name>~?IDENT)\s*\(",
    )
});

/// 向后读取函数签名的行数上限（行）：每个参数各占一行时可容纳十余个参数，超出时不列出该函数。
const C_SIGNATURE_LINES: usize = 16;

/// 向后读取函数签名的字节数上限（字节）：[`C_SIGNATURE_LINES`] 行、每行 256 字节，用于限制
/// 单行极长的文件中每个候选行的读取量。
const C_SIGNATURE_BYTES: usize = 4096;

/// C、C++ 的函数定义：行首（无缩进）是返回类型，其后是名字和左括号，该行不含分号。
static C_FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(?P<head>[A-Za-z_][\w:<>,*&\s]*[\s*&])(?P<name>[A-Za-z_~][\w:~]*)\s*\([^;]*$")
});

/// C 的 `#define` 宏。
static C_DEFINE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*#\s*define\s+(?P<name>IDENT)"));

/// 返回类型写在上一行的 C 函数定义：行首的 `name(…`，不含分号。
static C_BARE_FUNCTION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(?P<name>[A-Za-z_]\w*)\s*\([^;]*$"));

/// 只有类型的一行：`static void`、`uint8_t *`。
static C_TYPE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[A-Za-z_][\w\s*&]*$"));

/// C 的全局变量和 `extern` 声明：行首的类型、名字和可选的数组维度，以 `;`、`,`、`=` 结尾。
static C_GLOBAL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(?P<head>(?:[A-Za-z_]\w*[\s*&]+)+)(?P<name>[A-Za-z_]\w*)\s*(?:\[[^\]]*\]\s*)*[;,=]")
});

/// C 的 `typedef` 别名：`typedef unsigned char u8;`、`typedef struct node node_t;`。
static C_TYPEDEF: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^typedef\b[^;(]*[\s*](?P<name>[A-Za-z_]\w*)\s*(?:\[[^\]]*\]\s*)*;"));

/// C 的函数指针 `typedef`：`typedef void (*uart_cb_t)(uint8_t);`。
static C_TYPEDEF_POINTER: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^typedef\b[^;]*\(\s*\*\s*(?P<name>[A-Za-z_]\w*)\s*\)\s*\("));

/// 行首 `}` 之后的名字：`} app_state_t;`；逗号分隔多个时取第一个。
static C_CLOSE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\}\s*(?P<name>[A-Za-z_]\w*)\s*(?:\[[^\]]*\]\s*)*[,;=]"));

/// GCC 的属性 `__attribute__((…))`。
static C_ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"__attribute__\s*\(\((?:[^()]|\([^()]*\))*\)\)"));

/// C 中以这些单词开头的行是语句。
const C_STATEMENTS: &[&str] = &[
    "return", "else", "if", "while", "for", "switch", "case", "default", "typedef", "goto",
    "break", "continue", "do", "sizeof",
];

/// 顶格的常量和变量：`const X`、`static mut Y`、`let z`、`var w`。
static TOP_VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^(?:export\s+)?(?:pub(?:\s*\([^)]*\))?\s+)?(?:const|static|let|var|val)\s+(?:mut\s+)?(?P<name>IDENT)",
    )
});

/// Python 模块顶层（行首无缩进）的赋值；`==` 比较不算。
static PY_ASSIGN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(?P<name>IDENT)\s*(?::[^=]*)?=(?:[^=]|$)"));

/// Jai 的声明以名字和冒号开头；双冒号后面的值决定是类型、过程、模块还是普通常量。
static JAI_DECL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?x) ^\s*(?:using\s+)?(?P<name>IDENT)\s*:
        (?: :\s* (?:
            (?P<ty>struct|enum_flags|enum|union|interface)\b
          | (?P<module>\#import\b)
          | (?P<proc>\(\s*(?:\)|$|(?:using\s+)?IDENT(?:\s*,\s*IDENT)*\s*:))
        ))?",
    )
});

/// shell 函数：`name() {` 或 `function name {`。
static SHELL_FUNCTION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*(?:function\s+(?P<name>[\w.:-]+)|(?P<bare>[\w.:-]+)\s*\(\))"));

/// Makefile 的目标，如 `build: deps`；`:=` 属于赋值，不匹配。
static MAKE_TARGET: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(?P<name>[\w./%$(){}-]+)\s*::?(?:[^=]|$)"));

/// Markdown 标题：行首的 `#` 到 `######` 加标题文字，末尾的 `#` 不属于标题。
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(?P<hashes>#{1,6})\s+(?P<name>.*?)\s*#*\s*$"));

/// INI 风格的小节：`[名字]` 或 `[[名字]]`。
static SECTION: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*\[\[?\s*(?P<name>[^\]]+?)\s*\]\]?"));

/// YAML 的键：行首的 `键:`，键可以用引号包住。
static YAML_KEY: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"^(?P<name>[\w.-]+|"[^"]+"|'[^']+')\s*:(?:\s|$)"#));

/// SQL 的 `CREATE TABLE`、`CREATE VIEW` 等语句；`IF NOT EXISTS` 不算名字的一部分。
static SQL_CREATE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:temp(?:orary)?\s+)?(?P<kw>table|view|function|procedure|index|trigger|type|schema|sequence)\s+(?:if\s+not\s+exists\s+)?(?P<name>[\w."`\[\]]+)"#,
    )
});

/// 不能作为方法名的关键字。
///
/// 它们后接括号和 `{` 的写法是控制语句或调用，如 `if (x) {`、`while (y) {`，不是方法定义。
const NOT_NAMES: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "with",
    "return",
    "else",
    "do",
    "try",
    "new",
    "function",
    "synchronized",
    "foreach",
    "using",
    "lock",
    "fixed",
    "when",
    "sizeof",
    "typeof",
];

/// 识别 C 系语言符号所需的跨行上下文。
#[derive(Default)]
struct CContext {
    /// 上一行非空代码。
    previous: String,
    /// 是否位于行首 `typedef` 开始、尚未被行首 `}` 结束的块内：块后的名字是类型。
    typedef_block: bool,
}

/// 返回 `text` 中的符号，按行号从小到大排列。
///
/// `language` 决定按哪种语言的写法识别。
pub fn symbols(text: &Rope, language: &Language) -> Vec<Symbol> {
    let mut found = Vec::new();
    // 上级栈，元素为（层级，名字，种类）；层级是缩进列数或 Markdown 标题级别。
    let mut parents: Vec<(usize, String, SymbolKind)> = Vec::new();
    let mut skip = Skip::default();
    let mut line = String::new();
    let mut c = CContext::default();
    let c_family = is_c_family(language);
    let mut jai = (language.id == "jai")
        .then(|| winc_syntax::by_id("jai").map(winc_syntax::Highlighter::new))
        .flatten();
    let mut tokens = Vec::new();

    for (i, slice) in text.lines().enumerate() {
        line.clear();
        line.extend(slice.chunks());
        let content = line.trim_end_matches(['\n', '\r']);

        if let Some(highlighter) = &mut jai {
            highlighter.tokens(text, i, &mut tokens);
            if highlighter.known_quoted(i) == Some(true)
                || tokens.first().is_some_and(|token| {
                    matches!(
                        token.kind,
                        winc_syntax::TokenKind::String | winc_syntax::TokenKind::Comment
                    ) && content.chars().take(token.start).all(char::is_whitespace)
                })
            {
                continue;
            }
        } else if skip.line(content, language) {
            continue;
        }
        let recognized = if c_family {
            let recognized = recognize_c(content, &c);
            c.advance(content);
            recognized
                .or_else(|| recognize(content, language))
                .or_else(|| {
                    let indent = indent_width(content);
                    let parent = parents.iter().rev().find(|(level, ..)| *level < indent)?;
                    let owner = match parent {
                        (_, name, SymbolKind::Type) => Some(name.as_str()),
                        (_, _, SymbolKind::Module) => None,
                        _ => return None,
                    };
                    recognize_c_member(text, i, content, indent, owner)
                })
        } else {
            recognize(content, language)
        };
        let Some((name, kind, col, level, container)) = recognized else {
            continue;
        };

        while parents.last().is_some_and(|(l, ..)| *l >= level) {
            parents.pop();
        }
        let parent = parents.last();
        // ArkTS 的函数体内，行末带 `{` 的调用是带尾随闭包的组件（`Column() {`），不是声明。
        if language.id == "arkts"
            && kind == SymbolKind::Function
            && matches!(
                parent,
                Some((_, _, SymbolKind::Function | SymbolKind::Method))
            )
            && !DECLARATION.is_match(content)
            && !ARROW.is_match(content)
        {
            continue;
        }
        let kind = match (kind, parent) {
            (SymbolKind::Function, Some((_, _, SymbolKind::Type | SymbolKind::Module))) => {
                SymbolKind::Method
            }
            _ => kind,
        };
        let container = container.or_else(|| parent.map(|(_, name, _)| name.clone()));
        let depth = parents.len();
        if kind.contains() {
            parents.push((level, name.clone(), kind));
        }
        found.push(Symbol {
            name,
            kind,
            line: i,
            col,
            container,
            depth,
            heading: if kind == SymbolKind::Heading {
                level as u8
            } else {
                0
            },
        });
    }
    found
}

/// 逐行跟踪注释和多行字符串的状态，用于跳过其中的行：块注释、长括号（Lua 的 `[[…]]`、
/// `--[[…]]`）、Python 的三引号字符串、Markdown 的围栏代码块。
#[derive(Default)]
struct Skip {
    /// 位于块注释内时，结束它的写法。
    block_comment: Option<&'static str>,
    /// 位于长括号内时，结束它的写法（`]`、若干个 `=`、`]`）。
    long_bracket: Option<String>,
    /// 位于三引号字符串内。
    docstring: bool,
    /// 位于 Markdown 的围栏代码块内。
    fence: bool,
}

impl Skip {
    /// 是否应跳过 `content` 这一行（位于注释、多行字符串或代码块内）；同时更新跨行状态。
    fn line(&mut self, content: &str, language: &Language) -> bool {
        let trimmed = content.trim_start();

        if language.id == "markdown" {
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                self.fence = !self.fence;
                return true;
            }
            return self.fence;
        }

        if let Some(close) = self.block_comment {
            self.block_comment = (!content.contains(close)).then_some(close);
            return true;
        }
        for &(open, close) in language.block_comments {
            if let Some(rest) = trimmed.strip_prefix(open) {
                self.block_comment = (!rest.contains(close)).then_some(close);
                return true;
            }
        }

        if let Some(comment) = language.long_brackets {
            if let Some(close) = &self.long_bracket {
                if content.contains(close.as_str()) {
                    self.long_bracket = None;
                }
                return true;
            }
            // 开头所在的行按其余规则处理：`local text = [[` 是定义，`--[[` 是注释。
            self.long_bracket = long_bracket_left_open(content, comment);
        }

        if language.triple_quotes {
            let quotes = content.matches("\"\"\"").count() + content.matches("'''").count();
            let inside = self.docstring;
            if quotes % 2 == 1 {
                self.docstring = !self.docstring;
            }
            if inside || (quotes > 0 && trimmed.starts_with(['"', '\''])) {
                return true;
            }
        }

        language
            .line_comments
            .iter()
            .any(|comment| trimmed.starts_with(comment) && !trimmed.starts_with("#define"))
    }
}

/// `content` 中有长括号的开头（`[`、若干个 `=`、`[`）而没有在本行结束时，返回结束它的写法。
///
/// 引号中的内容除外；行注释 `comment` 之后只有紧跟的长括号是开头，其余到行尾都是注释。
fn long_bracket_left_open(content: &str, comment: &str) -> Option<String> {
    let bytes = content.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if let quote @ (b'"' | b'\'') = bytes[at] {
            at += 1;
            while at < bytes.len() && bytes[at] != quote {
                at += 1 + usize::from(bytes[at] == b'\\');
            }
            at += 1;
            continue;
        }
        let rest = &content[at..];
        let commented = rest.starts_with(comment);
        let open = at + if commented { comment.len() } else { 0 };
        let after = &content[open..];
        let level = after.strip_prefix('[').map(|inner| {
            let level = inner.bytes().take_while(|&b| b == b'=').count();
            (level, inner[level..].starts_with('['))
        });
        match level {
            Some((level, true)) => {
                let close = format!("]{}]", "=".repeat(level));
                let body = open + level + 2;
                match content[body..].find(&close) {
                    Some(end) => at = body + end + close.len(),
                    None => return Some(close),
                }
            }
            _ if commented => return None,
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    None
}

/// 是否是 C 系语言（C、C++、Objective-C）。
pub(super) fn is_c_family(language: &Language) -> bool {
    matches!(language.id, "c" | "cpp" | "objective-c" | "objective-cpp")
}

impl CContext {
    /// 读过一行 `content` 之后更新上下文。
    fn advance(&mut self, content: &str) {
        if content.trim().is_empty() {
            return;
        }
        if content.starts_with("typedef") && !content.contains(';') {
            self.typedef_block = true;
        } else if content.starts_with('}') {
            self.typedef_block = false;
        }
        content.clone_into(&mut self.previous);
    }
}

/// 识别 C 系语言行首（无缩进）的符号，返回值同 [`recognize`]：`typedef` 别名、`} name_t;`、
/// 全局变量，以及返回类型在上一行或带 `__attribute__` 的函数定义。
fn recognize_c(
    content: &str,
    c: &CContext,
) -> Option<(String, SymbolKind, usize, usize, Option<String>)> {
    if content.starts_with(char::is_whitespace) {
        return None;
    }
    let symbol = |name: regex::Match<'_>, kind: SymbolKind| {
        let col = content[..name.start()].chars().count();
        Some((name.as_str().to_owned(), kind, col, 0, None))
    };
    if let Some(caps) = C_TYPEDEF_POINTER
        .captures(content)
        .or_else(|| C_TYPEDEF.captures(content))
    {
        return symbol(caps.name("name")?, SymbolKind::Type);
    }
    if let Some(caps) = C_CLOSE.captures(content) {
        let kind = if c.typedef_block {
            SymbolKind::Type
        } else {
            SymbolKind::Variable
        };
        return symbol(caps.name("name")?, kind);
    }
    let first = content
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .next()
        .unwrap_or_default();
    if C_STATEMENTS.contains(&first) {
        return None;
    }
    // 属性替换为等长空白，列号不变。
    let plain = C_ATTRIBUTE.replace_all(content, |m: &regex::Captures<'_>| " ".repeat(m[0].len()));
    let code = plain.trim_start();
    let skipped = plain.len() - code.len();
    if plain != content
        && let Some(caps) = C_FUNCTION.captures(code)
        && !NOT_NAMES.contains(&&caps["name"])
    {
        let name = caps.name("name")?;
        let col = plain[..skipped + name.start()].chars().count();
        return Some((name.as_str().to_owned(), SymbolKind::Function, col, 0, None));
    }
    if let Some(caps) = C_BARE_FUNCTION.captures(content)
        && !NOT_NAMES.contains(&&caps["name"])
        && C_TYPE_LINE.is_match(&c.previous)
        && !c.previous.starts_with(char::is_whitespace)
        && !C_STATEMENTS
            .iter()
            .any(|w| c.previous.split_whitespace().next() == Some(w))
    {
        return symbol(caps.name("name")?, SymbolKind::Function);
    }
    if let Some(caps) = C_GLOBAL.captures(content) {
        let head = caps["head"].trim_end_matches(|ch: char| ch.is_whitespace() || ch == '*');
        // 单个单词后接两侧带空格的 `*` 是乘法；`struct node;` 是前置声明。
        let multiply = !head.contains(char::is_whitespace) && caps["head"].ends_with(" * ");
        let forward = matches!(head, "struct" | "enum" | "union" | "class");
        if !multiply && !forward {
            return symbol(caps.name("name")?, SymbolKind::Variable);
        }
    }
    None
}

/// 识别类型或命名空间内带缩进的 C++ 函数定义（包括按 C 高亮的 `.h`），返回值同 [`recognize`]。
///
/// 签名可以折成多行，函数体可以与左花括号同一行；只有声明没有函数体时不识别。`owner` 是所在
/// 类型的名字：没有返回类型的只认与它同名的构造函数和析构函数。名字的行列是它原来的位置。
fn recognize_c_member(
    text: &Rope,
    line: usize,
    content: &str,
    indent: usize,
    owner: Option<&str>,
) -> Option<(String, SymbolKind, usize, usize, Option<String>)> {
    let caps = C_MEMBER_START.captures(content)?;
    let name = caps.name("name")?;
    let first = content.split_whitespace().next()?;
    if NOT_NAMES.contains(&name.as_str())
        || NOT_NAMES.contains(&first)
        || C_STATEMENTS.contains(&first)
    {
        return None;
    }
    if caps.name("head").is_none() && owner != Some(name.as_str().trim_start_matches('~')) {
        return None;
    }
    let mut signature = CSignature::default();
    let mut bytes = content.len();
    let mut body = signature.scan(&content[caps.get(0)?.end()..]);
    let mut next = String::new();
    for slice in text.lines_at(line + 1).take(C_SIGNATURE_LINES) {
        bytes += slice.len_bytes();
        if body.is_some() || bytes > C_SIGNATURE_BYTES {
            break;
        }
        next.clear();
        next.extend(slice.chunks());
        body = signature.scan(&next);
    }
    if body != Some(true) {
        return None;
    }
    let col = content[..name.start()].chars().count();
    Some((
        name.as_str().to_owned(),
        SymbolKind::Function,
        col,
        indent,
        None,
    ))
}

/// 逐行读取函数左括号之后的内容，判断签名之后是函数体还是声明的结尾。
struct CSignature {
    /// 尚未闭合的圆括号层数；从参数列表内开始，为 0 时位于参数列表之后。
    depth: usize,
    /// 位于块注释内。
    comment: bool,
}

impl Default for CSignature {
    fn default() -> Self {
        Self {
            depth: 1,
            comment: false,
        }
    }
}

impl CSignature {
    /// 读入一行 `line`：读到函数体的左花括号或构造函数初始化列表的 `:` 时返回 `Some(true)`，
    /// 读到声明的结尾或函数签名中不会出现的符号时返回 `Some(false)`，尚无结论时返回 `None`。
    ///
    /// 注释、字符串和字符字面量中的内容不参与判断；圆括号内（参数、默认值、`noexcept(…)`）
    /// 只计括号层数。
    fn scan(&mut self, line: &str) -> Option<bool> {
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let next = bytes.get(i + 1).copied();
            if self.comment {
                let closed = bytes[i] == b'*' && next == Some(b'/');
                self.comment = !closed;
                i += if closed { 2 } else { 1 };
                continue;
            }
            match bytes[i] {
                b'/' if next == Some(b'/') => return None,
                b'/' if next == Some(b'*') => {
                    self.comment = true;
                    i += 1;
                }
                quote @ (b'"' | b'\'') => {
                    i += 1;
                    while i < bytes.len() && bytes[i] != quote {
                        i += if bytes[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'(' => self.depth += 1,
                b')' if self.depth == 0 => return Some(false),
                b')' => self.depth -= 1,
                _ if self.depth > 0 => {}
                b'{' => return Some(true),
                // `::` 是尾置返回类型中的限定名；单个 `:` 之后是构造函数的初始化列表。
                b':' if next == Some(b':') => i += 1,
                b':' => return Some(true),
                // `->` 之后是尾置返回类型。
                b'-' if next == Some(b'>') => i += 1,
                b';' | b'=' | b'}' | b',' | b'?' | b'.' | b'+' | b'-' | b'/' | b'|' | b'^'
                | b'!' | b'%' => return Some(false),
                _ => {}
            }
            i += 1;
        }
        None
    }
}

/// 识别一行中的符号，返回（名字，种类，列，层级，行内写明的上级）。
///
/// 列是名字的字符偏移（从 0 起）；层级是缩进列数（Tab 按 4 列计）或 Markdown 标题级别。
/// 行内写明的上级只有 Go 方法的接收者类型。
fn recognize(
    content: &str,
    language: &Language,
) -> Option<(String, SymbolKind, usize, usize, Option<String>)> {
    let indent = indent_width(content);
    let found = |caps: &regex::Captures<'_>, kind: SymbolKind| {
        let name = caps.name("name")?;
        let col = content[..name.start()].chars().count();
        Some((name.as_str().to_owned(), kind, col, indent, None))
    };

    match language.id {
        "jai" => {
            let caps = JAI_DECL.captures(content)?;
            let kind = if caps.name("ty").is_some() {
                SymbolKind::Type
            } else if caps.name("proc").is_some() {
                SymbolKind::Function
            } else if caps.name("module").is_some() {
                SymbolKind::Module
            } else if indent == 0 {
                SymbolKind::Variable
            } else {
                return None;
            };
            return found(&caps, kind);
        }
        "markdown" | "mdx" => {
            let caps = HEADING.captures(content)?;
            let level = caps["hashes"].len();
            let (name, kind, col, _, _) = found(&caps, SymbolKind::Heading)?;
            return (!name.is_empty()).then_some((name, kind, col, level, None));
        }
        "toml" | "ini" | "properties" => {
            return found(&SECTION.captures(content)?, SymbolKind::Section);
        }
        "yaml" => return found(&YAML_KEY.captures(content)?, SymbolKind::Section),
        "sql" => {
            let caps = SQL_CREATE.captures(content)?;
            let kind = match caps["kw"].to_lowercase().as_str() {
                "function" | "procedure" | "trigger" => SymbolKind::Function,
                _ => SymbolKind::Type,
            };
            return found(&caps, kind);
        }
        "makefile" => {
            if let Some(caps) = MAKE_TARGET.captures(content)
                && !caps["name"].starts_with('.')
            {
                return found(&caps, SymbolKind::Function);
            }
            return None;
        }
        "shell" | "fish" => {
            let caps = SHELL_FUNCTION.captures(content)?;
            let name = caps.name("name").or_else(|| caps.name("bare"))?;
            let col = content[..name.start()].chars().count();
            return Some((
                name.as_str().to_owned(),
                SymbolKind::Function,
                col,
                indent,
                None,
            ));
        }
        "text" | "json" | "html" | "xml" | "svg" | "css" | "scss" | "sass" | "less" | "wxss"
        | "dockerfile" | "dotenv" | "ignore" | "gitattributes" | "codeowners" | "nginx"
        | "restructuredtext" | "asciidoc" | "apache" | "caddy" | "kdl" | "handlebars" => {
            return None;
        }
        _ => {}
    }

    if language.id == "go"
        && let Some(caps) = GO_METHOD.captures(content)
    {
        let (name, _, col, level, _) = found(&caps, SymbolKind::Method)?;
        return Some((
            name,
            SymbolKind::Method,
            col,
            level,
            Some(caps["recv"].to_owned()),
        ));
    }
    if language.id == "rust"
        && let Some(caps) = RUST_IMPL.captures(content)
    {
        let name = caps["name"].trim_end().to_owned();
        let col = content[..caps.name("name")?.start()].chars().count();
        return Some((name, SymbolKind::Module, col, indent, None));
    }
    if let Some(caps) = DECLARATION.captures(content)
        && !c_type_use(&caps, content, language)
    {
        let kind = match &caps["kw"] {
            "mod" | "module" | "namespace" | "extension" => SymbolKind::Module,
            "class" | "struct" | "enum" | "trait" | "interface" | "type" | "union" | "protocol"
            | "object" | "record" => SymbolKind::Type,
            _ => SymbolKind::Function,
        };
        return found(&caps, kind);
    }
    if let Some(caps) = ARROW.captures(content) {
        return found(&caps, SymbolKind::Function);
    }

    let c_family = is_c_family(language);
    let braces = c_family
        || matches!(
            language.id,
            "javascript"
                | "typescript"
                | "arkts"
                | "vue"
                | "wxml"
                | "wxs"
                | "java"
                | "groovy"
                | "scala"
                | "kotlin"
        );
    if braces
        && let Some(caps) = METHOD.captures(content)
        && !NOT_NAMES.contains(&&caps["name"])
    {
        return found(&caps, SymbolKind::Function);
    }
    if c_family {
        if let Some(caps) = C_FUNCTION.captures(content) {
            let first = caps["head"].split_whitespace().next().unwrap_or_default();
            let statement = matches!(
                first,
                "return" | "else" | "if" | "while" | "for" | "switch" | "case" | "typedef" | "goto"
            );
            if !statement && !NOT_NAMES.contains(&&caps["name"]) {
                return found(&caps, SymbolKind::Function);
            }
        }
        if let Some(caps) = C_DEFINE.captures(content) {
            return found(&caps, SymbolKind::Variable);
        }
    }
    // C 系语言的 `static int x` 把类型写在名字之前，由 [`recognize_c`] 识别；这里直接返回，
    // 避免 `TOP_VARIABLE` 把该声明误判为名为 `int` 的变量。
    if c_family {
        return None;
    }
    if let Some(caps) = TOP_VARIABLE.captures(content) {
        return found(&caps, SymbolKind::Variable);
    }
    if language.id == "python"
        && let Some(caps) = PY_ASSIGN.captures(content)
    {
        return found(&caps, SymbolKind::Variable);
    }
    None
}

/// `struct`、`enum`、`union` 后的名字是否是类型的使用：其后不是 `{`、`:`（C++ 继承）或行尾，
/// 如 `struct node *next;`、`struct node;`。
fn c_type_use(caps: &regex::Captures<'_>, content: &str, language: &Language) -> bool {
    if !is_c_family(language) || !matches!(&caps["kw"], "struct" | "enum" | "union") {
        return false;
    }
    let Some(name) = caps.name("name") else {
        return false;
    };
    let rest = content[name.end()..].trim_start();
    !(rest.is_empty() || rest.starts_with(['{', ':']) || rest.starts_with("//"))
}

/// 返回行首空白的宽度（列），Tab 按 4 列计，其他空白字符按 1 列计。
fn indent_width(content: &str) -> usize {
    content
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}
