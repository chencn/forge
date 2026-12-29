//! 语言的元数据：文件类型识别、注释符与编辑行为，以及全部语言的列表。
//!
//! 各语言的元数据由 `languages/` 中的定义生成到 `generated.rs` 与 `generated/`。
//! 本模块提供查找与识别。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{PoisonError, RwLock};

use crate::LanguageRegistry;

mod generated;
mod names;
mod plugins;
pub use names::FileNames;
pub use plugins::LanguageDefinition;

/// 一种语言的元数据，全部是静态数据。
///
/// 内置语言和插件语言均复用静态实例。相等性由实例地址确定。
#[derive(Debug)]
pub struct Language {
    /// 语言的唯一标识，小写，用于按 id 查找（例如 `rust`、`cpp`）。
    pub id: &'static str,
    /// 状态栏上显示的名字（例如 `Rust`、`C++`）。
    pub name: &'static str,
    /// 文件扩展名（不含点，小写），用于按扩展名识别。
    pub extensions: &'static [&'static str],
    /// 需要按完整文件名识别的文件（例如 `Makefile`、`.gitignore`），区分大小写。
    pub file_names: &'static [&'static str],
    /// 按文件名开头识别的文件（例如 `Dockerfile.` 对应 `Dockerfile.dev`），区分大小写。
    ///
    /// 只在扩展名认不出时使用：`Dockerfile.dev` 的扩展名 `dev` 不对应任何语言，而
    /// `Dockerfile.md` 是 Markdown 文档。
    pub name_prefixes: &'static [&'static str],
    /// 首行 `#!` 中的解释器名（例如 `python`、`bash`），用于识别没有扩展名的脚本。
    ///
    /// 解释器名去掉路径和末尾的版本号（`/usr/bin/python3.12` 为 `python`），`env` 取其后的参数。
    pub interpreters: &'static [&'static str],
    /// 复用其着色规则的内置语言。插件语言用它沿用内置语言的高亮，同时保持自己的标识。
    pub(crate) base: Option<&'static Language>,
    /// 按需返回用于连续分析的 limn 规则。
    pub(crate) limn: Option<fn() -> &'static limn::Grammar>,
    /// 将普通范围中符合命名习惯的标识符着色为类型。
    pub(crate) capitalized_types: bool,
    /// 名字是否不区分大小写（SQL 为真），用于查找用法。
    pub ignore_case: bool,
    /// 行注释符；语言没有行注释时为空。第一个用于切换注释。
    pub line_comments: &'static [&'static str],
    /// 块注释的开头与结尾；语言没有块注释时为空。
    pub block_comments: &'static [(&'static str, &'static str)],
    /// 块注释是否可以嵌套（Rust、Swift、Haskell 的 `/* /* */ */`）。
    pub nested_comments: bool,
    /// 单引号是否界定字符串，决定键入单引号时是否自动配对。
    pub single_quote_string: bool,
    /// 反引号是否界定字符串，决定键入反引号时是否自动配对。
    pub backtick_string: bool,
    /// 是否支持三引号字符串（文档字符串）。
    pub triple_quotes: bool,
    /// 可以直接接起始引号的字符串前缀（`f`、`u8`）：ASCII 字母开头的字母和数字，不区分大小写。
    pub string_prefixes: &'static [&'static str],
    /// 长注释的开头（Lua 的 `--[[`、`CMake` 的 `#[[`），用于提取符号的说明；不支持时为 `None`。
    pub long_brackets: Option<&'static str>,
    /// 是否自动配对中文标点（`「」`、`《》` 等），用于文档类语言。
    pub cjk_pairs: bool,
    /// 字符串中的名字是否算作用法（样式表与标记语言中的类名、id）。
    pub names_in_strings: bool,
    /// 选中文字后键入时包围选区、而不替换选区的字符。
    ///
    /// 括号和引号对所有语言都会包围选区，不列在此字段中。Markdown 为 `*`、`_`、`~`、`$`，
    /// 对应 GFM 的强调、删除线标记与常用的数学公式定界符：输入两个 `*` 得到粗体标记。
    pub surround: &'static [char],
    /// 除字母、数字和 `_` 外，名字中间还可以有的字符（CSS 类名和 Clojure 中的 `-`、JS 中的
    /// `$`），用于转到定义和查找用法时取光标处的名字。
    pub name_chars: &'static [char],
    /// 只能出现在名字开头的字符，可以连写（PHP 的 `$name`、Ruby 的 `@name`、`@@name`）。
    pub name_sigils: &'static [char],
    /// 只能出现在名字末尾的一个字符（Ruby、Elixir 的 `valid?`、`save!`）。
    pub name_suffixes: &'static [char],
    /// 回车时，光标之前最近的非空白字符是这些字符则多缩进一级。
    pub indent_after: &'static [char],
    /// 回车时，光标之前以开始标签（如 `<div class="a">`）结尾则多缩进一级（HTML、XML）。
    ///
    /// 结束标签、自闭合标签、空元素（`<br>`）和同一行里闭合的标签不算，缩进规则见
    /// [`winc_core::edit::newline`]。
    pub tag_indent: bool,
    /// 一级缩进的文字。
    pub indent_unit: &'static str,
    /// 是否有只用于文件第一行的规则。
    pub first_line: bool,
}

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Language {}

/// 彼此之间可以引用名字的语言：同一组中，一种语言定义的名字可能在另一种语言的文件中使用。
///
/// 查找用法时只看与当前文件相关的语言，其他语言（文档、数据文件）中同名的文字不算用法。
const RELATED: &[&[&str]] = &[
    &["c", "cpp", "objective-c", "objective-cpp"],
    &[
        "javascript",
        "typescript",
        "arkts",
        "html",
        "vue",
        "svelte",
        "astro",
        "angular",
        "liquid",
        "nunjucks",
        "jinja",
        "handlebars",
        "wxml",
        "wxs",
    ],
    &[
        "css",
        "scss",
        "sass",
        "less",
        "html",
        "vue",
        "svelte",
        "astro",
        "angular",
        "liquid",
        "nunjucks",
        "jinja",
        "handlebars",
        "wxml",
        "wxss",
    ],
    &["java", "kotlin", "scala", "groovy"],
    &["shell", "dockerfile", "makefile"],
    &["elixir", "erlang"],
    &["csharp", "fsharp"],
];

impl Language {
    /// 语言是否具有可用的着色规则。
    pub fn has_highlighting(&self) -> bool {
        let rules = self.base.unwrap_or(self);
        rules.limn.is_some() || crate::runtime::has_builtin_rules(rules.id)
    }

    /// 返回提供着色规则的语言：插件语言复用内置语言时为该内置语言，其他语言为自身。
    pub(crate) fn rules(&'static self) -> &'static Language {
        self.base.unwrap_or(self)
    }

    /// 返回一个会被识别为这种语言的文件名：`stem` 加上第一个扩展名；没有扩展名的语言用第一个
    /// 按完整文件名识别的名字（如 `Makefile`），两者都没有时为 `None`。
    pub fn file_name(&self, stem: &str) -> Option<String> {
        match (self.extensions.first(), self.file_names.first()) {
            (Some(extension), _) => Some(format!("{stem}.{extension}")),
            (None, Some(name)) => Some((*name).to_owned()),
            (None, None) => None,
        }
    }

    /// 是否与 `other` 是同一种语言，或者同属一组相关的语言（`RELATED`）。
    pub fn is_related(&self, other: &Language) -> bool {
        self.id == other.id
            || RELATED
                .iter()
                .any(|group| group.contains(&self.id) && group.contains(&other.id))
    }

    /// `c` 是否可以作为名字中的字符（字母、数字、`_` 和 [`Language::name_chars`]）。
    pub fn is_name_char(&self, c: char) -> bool {
        c.is_alphanumeric() || c == '_' || self.name_chars.contains(&c)
    }

    /// `word` 是否是一个名字。
    ///
    /// 名字以可选的前缀字符开头，主体是字母、`_` 或 [`Language::name_chars`]，末尾可以有一个后缀
    /// 字符。
    pub fn is_name(&self, word: &str) -> bool {
        let body = word.trim_start_matches(|c| self.name_sigils.contains(&c));
        let body = match body.chars().last() {
            Some(c) if self.name_suffixes.contains(&c) => &body[..body.len() - c.len_utf8()],
            _ => body,
        };
        let mut chars = body.chars();
        chars
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_' || self.name_chars.contains(&c))
            && chars.all(|c| self.is_name_char(c))
    }

    /// 返回 `chars` 中第 `col` 个字符处（或紧挨在它之前）的名字的字符范围。
    ///
    /// 该位置没有名字时返回 `None`。
    ///
    /// 范围包含开头的前缀字符（[`Language::name_sigils`]）和末尾的后缀字符（见
    /// [`Language::is_name`]）。
    pub fn name_range(&self, chars: &[char], col: usize) -> Option<std::ops::Range<usize>> {
        let inside = |k: usize| chars.get(k).is_some_and(|&c| self.is_name_char(c));
        let at = if inside(col) {
            col
        } else if col > 0 && inside(col - 1) {
            col - 1
        } else {
            return None;
        };
        let mut start = at;
        while start > 0 && self.is_name_char(chars[start - 1]) {
            start -= 1;
        }
        while start > 0 && self.name_sigils.contains(&chars[start - 1]) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < chars.len() && self.is_name_char(chars[end]) {
            end += 1;
        }
        if chars
            .get(end)
            .is_some_and(|c| self.name_suffixes.contains(c))
        {
            end += 1;
        }
        let word: String = chars[start..end].iter().collect();
        self.is_name(&word).then_some(start..end)
    }

    /// 返回切换注释时插入的注释前缀；语言没有行注释时返回 `None`。
    ///
    /// 行注释符之后加一个空格（`# `、`; `、`:: `）；已经以空格结尾的（批处理的 `REM `）原样返回。
    pub fn comment_prefix(&self) -> Option<&'static str> {
        self.line_comments.first().map(|&c| match c {
            "#" => "# ",
            "//" => "// ",
            "--" => "-- ",
            ";" => "; ",
            "%" => "% ",
            "::" => ":: ",
            other => other,
        })
    }

    /// 内容是否以正文、日志或补丁片段为主，其中的括号不一定成对。
    pub fn is_prose(&self) -> bool {
        matches!(
            self.id,
            "text" | "markdown" | "mdx" | "restructuredtext" | "asciidoc" | "log" | "diff"
        )
    }

    /// 键入单引号时是否自动补全另一半。
    ///
    /// 除词法上以单引号界定字符串的语言外，C/C++/Java/C#/Go/Vue/HTML 等以单引号表示字符字面量
    /// 或模板字符串的语言以及纯文本也支持自动配对（`don't` 等紧跟单词的撇号由编辑层单独抑制）；
    /// Rust 生命周期、函数式/Lisp 引述、标记文档等易冲突的语言不自动配对。
    pub fn auto_pair_single_quote(&self) -> bool {
        if self.single_quote_string || self.id == "text" {
            return true;
        }
        !self.is_prose()
            && !matches!(
                self.id,
                "rust"
                    | "ocaml"
                    | "haskell"
                    | "fsharp"
                    | "lean"
                    | "ada"
                    | "vhdl"
                    | "common-lisp"
                    | "clojure"
                    | "scheme"
                    | "latex"
                    | "typst"
                    | "vb"
                    | "assembly"
                    | "llvm"
                    | "wat"
                    | "json"
                    | "xml"
                    | "svg"
                    | "ini"
                    | "properties"
                    | "csv"
                    | "tsv"
                    | "http"
                    | "ignore"
                    | "gitattributes"
                    | "codeowners"
            )
    }

    /// 键入反引号时是否自动补全另一半。
    ///
    /// 涵盖以反引号界定模板/原始字符串的语言，以及 Markdown、MDX、Vue、HTML 等常用反引号表示
    /// 行内代码或内嵌脚本的语言和纯文本。
    pub fn auto_pair_backtick(&self) -> bool {
        self.backtick_string
            || matches!(
                self.id,
                "text"
                    | "markdown"
                    | "mdx"
                    | "html"
                    | "vue"
                    | "svelte"
                    | "astro"
                    | "angular"
                    | "wxml"
                    | "wxs"
            )
    }
}

/// 纯文本的元数据，也是各语言没有写出的字段的默认值。
const DEFAULT: Language = Language {
    id: "text",
    name: "Plain Text",
    extensions: &[],
    file_names: &[],
    name_prefixes: &[],
    interpreters: &[],
    base: None,
    limn: None,
    capitalized_types: false,
    ignore_case: false,
    line_comments: &[],
    block_comments: &[],
    nested_comments: false,
    single_quote_string: false,
    backtick_string: false,
    triple_quotes: false,
    string_prefixes: &[],
    long_brackets: None,
    cjk_pairs: false,
    names_in_strings: false,
    surround: &[],
    name_chars: &[],
    name_sigils: &[],
    name_suffixes: &[],
    indent_after: &[],
    tag_indent: false,
    indent_unit: "    ",
    first_line: false,
};

/// 纯文本：没有高亮规则，识别不出语言时使用。
static PLAIN: Language = DEFAULT;

/// 返回支持高亮的全部语言（不含纯文本），顺序与识别时一致。
pub fn languages() -> &'static [&'static Language] {
    generated::LANGUAGES
}

/// 按 id 或状态栏上显示的名字查找语言，不区分大小写（例如 `json`、`JSON`、`c++`）。
///
/// 纯文本不在查找范围内；找不到时返回 `None`。
pub fn find(key: &str) -> Option<&'static Language> {
    languages()
        .iter()
        .find(|l| l.id.eq_ignore_ascii_case(key) || l.name.eq_ignore_ascii_case(key))
        .copied()
}

/// 按 id 查找语言（区分大小写），包括纯文本 `text`；找不到时返回 `None`。
///
/// 用于读回保存过的语言 id：只按 id 查找，不按名字查找。
pub fn by_id(id: &str) -> Option<&'static Language> {
    if id == PLAIN.id {
        return Some(&PLAIN);
    }
    languages().iter().find(|l| l.id == id).copied()
}

/// 代码块信息字符串中常用、但既不是语言 id 也不是扩展名的写法，以及对应的语言 id。
const FENCE_ALIASES: &[(&str, &str)] = &[
    ("make", "makefile"),
    ("objc", "objective-c"),
    ("golang", "go"),
    ("docker", "dockerfile"),
    ("pwsh", "powershell"),
    ("terraform", "hcl"),
    ("console", "shell"),
    ("octave", "matlab"),
    ("racket", "scheme"),
    ("delphi", "pascal"),
    ("lean4", "lean"),
    ("vbnet", "vb"),
    ("apacheconf", "apache"),
];

/// 返回 Markdown 代码块信息字符串指明的语言。认不出时返回 `None`。
///
/// 取信息字符串的第一个单词，依次按语言 id 或名字、常用别名、扩展名查找。
pub fn fence(info: &str) -> Option<&'static Language> {
    let word = &info[winc_core::text::fence::language_in_info(info)?];
    find(word)
        .or_else(|| {
            FENCE_ALIASES
                .iter()
                .find(|(alias, _)| alias.eq_ignore_ascii_case(word))
                .and_then(|(_, id)| find(id))
        })
        .or_else(|| {
            let language = detect(&format!("x.{word}"));
            (!std::ptr::eq(language, &PLAIN)).then_some(language)
        })
}

/// 用户为扩展名指定的语言：扩展名（小写）→ 语言。
static EXTENSION_LANGUAGES: RwLock<BTreeMap<String, UserLanguage>> = RwLock::new(BTreeMap::new());

/// 用户指定的一种语言。
enum UserLanguage {
    /// 内置语言。
    Builtin(&'static Language),
    /// 内置语言中没有的标识，识别文件时在窗口的插件语言中查找。
    Other(String),
}

/// 设置用户为扩展名指定的语言，替换之前的设置；`pairs` 中每项为（扩展名，语言 id）。
///
/// 设置对整个进程生效，优先于内置规则对同一扩展名的识别。扩展名不区分大小写，语言可写 id 或
/// 名字（不区分大小写）。内置语言中没有的语言只在提供它的插件启用的窗口中生效。
pub fn set_extension_languages<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let table = (pairs.into_iter())
        .map(|(extension, id)| {
            let language =
                find(id).map_or_else(|| UserLanguage::Other(id.to_owned()), UserLanguage::Builtin);
            (extension.to_ascii_lowercase(), language)
        })
        .collect();
    *EXTENSION_LANGUAGES
        .write()
        .unwrap_or_else(PoisonError::into_inner) = table;
}

/// 窗口中额外识别的文件类型，按扩展名或完整文件名查询。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileAssociations {
    files: FileNames<&'static Language>,
    languages: Vec<&'static Language>,
    runtime: Option<RuntimeLanguages>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RuntimeLanguages {
    registry: LanguageRegistry,
    ids: BTreeSet<&'static str>,
}

impl FileAssociations {
    /// 没有任何额外文件类型的共享空集合，按它识别等同于只用内置规则。
    pub fn empty() -> &'static Self {
        static EMPTY: FileAssociations = FileAssociations {
            files: FileNames::empty(),
            languages: Vec::new(),
            runtime: None,
        };
        &EMPTY
    }

    /// 记录该窗口提供词法规则的插件语言。
    pub fn set_runtime(
        &mut self,
        registry: LanguageRegistry,
        ids: impl Iterator<Item = &'static str>,
    ) {
        self.runtime = Some(RuntimeLanguages {
            registry,
            ids: ids.collect(),
        });
    }

    /// 返回与 `origin` 相关联语言（含用户文件关联）的 glob 列表；纯文本返回空列表。
    pub fn related_file_globs(&self, origin: &'static Language) -> Vec<String> {
        if origin.id == "text" {
            return Vec::new();
        }
        let mut globs = BTreeSet::new();
        for lang in languages()
            .iter()
            .copied()
            .chain(std::iter::once(origin))
            .chain(self.languages.iter().copied())
            .filter(|lang| origin.is_related(lang))
        {
            for ext in lang.extensions {
                globs.insert(format!("*.{ext}"));
            }
            for name in lang.file_names {
                globs.insert((*name).to_owned());
            }
            for prefix in lang.name_prefixes {
                globs.insert(format!("{prefix}*"));
            }
        }
        self.files
            .collect_globs(|lang| origin.is_related(lang), &mut globs);
        globs.into_iter().collect()
    }

    /// 返回为该语言提供词法规则的窗口注册表。
    pub fn registry(&self, language: &Language) -> Option<&LanguageRegistry> {
        self.runtime
            .as_ref()
            .filter(|runtime| runtime.ids.contains(language.id))
            .map(|runtime| &runtime.registry)
    }

    /// 窗口可使用的语言。没有注册语言时直接使用内置列表。
    pub fn languages(&self) -> &[&'static Language] {
        if self.languages.is_empty() {
            languages()
        } else {
            &self.languages
        }
    }

    /// 在内置语言和当前窗口的插件语言中按标识查找。
    pub fn by_id(&self, id: &str) -> Option<&'static Language> {
        if id == PLAIN.id {
            Some(&PLAIN)
        } else {
            self.languages()
                .iter()
                .find(|language| language.id == id)
                .copied()
        }
    }

    /// 在内置语言和当前窗口的插件语言中按标识或名称查找。
    pub fn find(&self, name: &str) -> Option<&'static Language> {
        self.languages()
            .iter()
            .find(|l| l.id.eq_ignore_ascii_case(name) || l.name.eq_ignore_ascii_case(name))
            .copied()
    }

    /// 注册一种插件语言。
    pub fn register(&mut self, language: &'static Language) {
        if self.languages.is_empty() {
            self.languages.extend_from_slice(languages());
        }
        self.languages.push(language);
    }

    /// 是否没有额外的语言或文件类型。
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.languages.is_empty()
    }

    /// 登记一种文件类型。已有对应语言时保留原值并返回否。
    pub fn insert(&mut self, name: &str, exact: bool, language: &'static Language) -> bool {
        self.files.insert(name, exact, language)
    }

    /// 依次按用户扩展名、额外的完整文件名、额外的多段扩展名（最长的匹配优先）、额外的扩展名和
    /// 内置规则识别语言，都认不出时按首行的 `#!` 行和模式行识别。
    pub fn detect(&self, file_name: &str, first_line: &str) -> &'static Language {
        self.user_language(file_name)
            .or_else(|| self.files.get(file_name).copied())
            .or_else(|| builtin(file_name))
            .or_else(|| first_line_language(first_line))
            .unwrap_or(&PLAIN)
    }

    /// 返回用户为文件名 `file_name` 的扩展名指定的语言，窗口中没有该语言时返回 `None`。
    fn user_language(&self, file_name: &str) -> Option<&'static Language> {
        let table = EXTENSION_LANGUAGES
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if table.is_empty() {
            return None;
        }
        match table.get(&extension(file_name)?)? {
            UserLanguage::Builtin(language) => Some(language),
            UserLanguage::Other(id) => self.find(id),
        }
    }
}

/// 文件名 `file_name` 是否以含多段的扩展名 `ext` 结尾（不区分大小写），且其前至少有一个字符。
fn matches_compound(file_name: &str, ext: &str) -> bool {
    let name = file_name.as_bytes();
    let ext = ext.as_bytes();
    name.len() > ext.len() + 1
        && name[name.len() - ext.len() - 1] == b'.'
        && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

/// 返回在状态栏选择语言时自动记住的扩展名（小写）：内置规则认不出文件名 `file_name`，且它有扩展名。
///
/// 以点开头、此外没有点的名字（如 `.env`）没有扩展名。
pub fn unrecognized_extension(file_name: &str) -> Option<String> {
    builtin(file_name).is_none().then(|| extension(file_name))?
}

/// 文件名 `file_name` 的扩展名（小写）；没有扩展名时返回 `None`。
///
/// 以点开头、此外没有点的名字（如 `.env`）没有扩展名。
fn extension(file_name: &str) -> Option<String> {
    let (stem, extension) = file_name.rsplit_once('.')?;
    (!stem.is_empty() && !extension.is_empty()).then(|| extension.to_ascii_lowercase())
}

/// 按文件名识别语言：先按用户为扩展名指定的语言（见 [`set_extension_languages`]），再按内置规则
/// 依次匹配完整文件名、扩展名（不区分大小写）和文件名开头。
///
/// 都认不出时返回纯文本的规则。
pub fn detect(file_name: &str) -> &'static Language {
    detect_with_first_line(file_name, "")
}

/// 按内置规则识别文件名 `file_name`；认不出时返回 `None`。
fn builtin(file_name: &str) -> Option<&'static Language> {
    if let Some(language) = languages()
        .iter()
        .find(|l| l.file_names.contains(&file_name))
    {
        return Some(language);
    }

    if let Some((stem, extension)) = file_name.rsplit_once('.') {
        // 多段扩展名（如 `component.html`）优先于单段扩展名（`html`），更长的匹配优先；
        // 仅在文件名含至少两个 `.` 时扫描，避免对普通文件增加遍历开销。
        if stem.contains('.')
            && let Some((language, _)) = languages()
                .iter()
                .filter_map(|language| {
                    let best = language
                        .extensions
                        .iter()
                        .filter(|ext| ext.contains('.') && matches_compound(file_name, ext))
                        .map(|ext| ext.len())
                        .max()?;
                    Some((language, best))
                })
                .reduce(|best, next| if next.1 > best.1 { next } else { best })
        {
            return Some(language);
        }

        let extension = extension.to_ascii_lowercase();
        if let Some(language) = languages()
            .iter()
            .find(|l| l.extensions.contains(&extension.as_str()))
        {
            return Some(language);
        }
        // 轮转的日志在扩展名之后带序号或日期（`app.log.1`、`app.log.2026-11-16`）。
        let rotated =
            !extension.is_empty() && extension.bytes().all(|b| b.is_ascii_digit() || b == b'-');
        if rotated
            && stem
                .to_ascii_lowercase()
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext == "log")
        {
            return Some(&generated::LOG);
        }
    }

    languages()
        .iter()
        .copied()
        .find(|l| l.name_prefixes.iter().any(|p| file_name.starts_with(p)))
}

/// 按文件名识别语言，认不出时再按首行 `first_line` 的 `#!` 行识别解释器（见
/// [`Language::interpreters`]），仍认不出时按首行的 `-*- ... -*-` 模式行识别。
pub fn detect_with_first_line(file_name: &str, first_line: &str) -> &'static Language {
    FileAssociations::empty().detect(file_name, first_line)
}

/// 按首行识别语言：先看 `#!` 行，再看 `-*- ... -*-` 模式行。
fn first_line_language(line: &str) -> Option<&'static Language> {
    shebang(line).or_else(|| mode_line(line))
}

/// 模式行中的模式名与语言 id 不同的对应关系。模式名已转为小写并去掉 `-mode` 后缀。
const MODE_ALIASES: &[(&str, &str)] = &[
    ("c++", "cpp"),
    ("objc", "objective-c"),
    ("objc++", "objective-cpp"),
    ("sh", "shell"),
    ("shell-script", "shell"),
    ("makefile-gmake", "makefile"),
    ("makefile-bsdmake", "makefile"),
    ("js", "javascript"),
    ("js2", "javascript"),
    ("ts", "typescript"),
    ("lisp", "common-lisp"),
];

/// 按首行的 `-*- ... -*-` 模式行识别语言，支持 `-*- C++ -*-` 和 `-*- mode: c++; ... -*-` 两种写法。
///
/// 没有模式行、没有 `mode` 变量或模式名不认识时返回 `None`。
fn mode_line(line: &str) -> Option<&'static Language> {
    let (_, rest) = line.split_once("-*-")?;
    let (body, _) = rest.split_once("-*-")?;
    let name = if body.contains(':') {
        body.split(';').find_map(|field| {
            let (key, value) = field.split_once(':')?;
            key.trim().eq_ignore_ascii_case("mode").then_some(value)
        })?
    } else {
        body
    };
    let name = name.trim().to_ascii_lowercase();
    let name = name.strip_suffix("-mode").unwrap_or(&name);
    let id = MODE_ALIASES
        .iter()
        .find_map(|&(mode, id)| (mode == name).then_some(id))
        .unwrap_or(name);
    find(id)
}

/// 按 `#!` 行识别语言；行首不是 `#!` 或解释器不认识时返回 `None`。
fn shebang(line: &str) -> Option<&'static Language> {
    let mut words = line.strip_prefix("#!")?.split_whitespace();
    let mut program = words.next()?.rsplit('/').next()?;
    // 跳过 `env` 的选项和环境变量赋值，按解释器的文件名识别语言。
    if program == "env" {
        program = words
            .find(|w| !w.starts_with('-') && !w.contains('='))?
            .rsplit('/')
            .next()?;
    }
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    languages()
        .iter()
        .find(|l| l.interpreters.contains(&name))
        .copied()
}
