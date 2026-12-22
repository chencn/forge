//! 由 `cargo xtask syntax` 根据 `languages/` 中的定义生成，不要手动修改。

use crate::lang::Language;

/// `ada` 的元数据。
pub(in crate::lang) static ADA: Language = Language {
    id: "ada",
    name: "Ada",
    extensions: &["adb", "ads", "ada"],
    limn: Some(limn::lang::ada),
    ignore_case: true,
    line_comments: &["--"],
    indent_after: &['('],
    ..crate::lang::DEFAULT
};

/// `angular` 的元数据。
pub(in crate::lang) static ANGULAR: Language = Language {
    id: "angular",
    name: "Angular",
    extensions: &["component.html"],
    limn: Some(limn::lang::angular),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `antlr` 的元数据。
pub(in crate::lang) static ANTLR: Language = Language {
    id: "antlr",
    name: "ANTLR",
    extensions: &["g4"],
    limn: Some(limn::lang::antlr),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `apache` 的元数据。
pub(in crate::lang) static APACHE: Language = Language {
    id: "apache",
    name: "Apache",
    file_names: &[".htaccess", "httpd.conf", "apache.conf", "apache2.conf"],
    limn: Some(limn::lang::apache),
    line_comments: &["#"],
    single_quote_string: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `arkts` 的元数据。
pub(in crate::lang) static ARKTS: Language = Language {
    id: "arkts",
    name: "ArkTS",
    extensions: &["ets"],
    limn: Some(limn::lang::arkts),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    backtick_string: true,
    name_chars: &['$'],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `asciidoc` 的元数据。
pub(in crate::lang) static ASCIIDOC: Language = Language {
    id: "asciidoc",
    name: "AsciiDoc",
    extensions: &["adoc", "asciidoc"],
    limn: Some(limn::lang::asciidoc),
    line_comments: &["//"],
    block_comments: &[("////", "////")],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `asl` 的元数据。
pub(in crate::lang) static ASL: Language = Language {
    id: "asl",
    name: "ASL",
    extensions: &["asl"],
    limn: Some(limn::lang::asl),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '('],
    ..crate::lang::DEFAULT
};

/// `assembly` 的元数据。
pub(in crate::lang) static ASSEMBLY: Language = Language {
    id: "assembly",
    name: "Assembly",
    extensions: &["asm", "s", "nasm"],
    limn: Some(limn::lang::asm),
    line_comments: &[";", "#"],
    single_quote_string: true,
    ..crate::lang::DEFAULT
};

/// `astro` 的元数据。
pub(in crate::lang) static ASTRO: Language = Language {
    id: "astro",
    name: "Astro",
    extensions: &["astro"],
    limn: Some(limn::lang::astro),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    first_line: true,
    ..crate::lang::DEFAULT
};

/// `awk` 的元数据。
pub(in crate::lang) static AWK: Language = Language {
    id: "awk",
    name: "AWK",
    extensions: &["awk", "gawk"],
    interpreters: &["awk", "gawk", "mawk", "nawk"],
    limn: Some(limn::lang::awk),
    line_comments: &["#"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `batch` 的元数据。
pub(in crate::lang) static BATCH: Language = Language {
    id: "batch",
    name: "Batch",
    extensions: &["bat", "cmd"],
    limn: Some(limn::lang::bat),
    ignore_case: true,
    line_comments: &["::", "REM ", "rem ", "Rem ", "@REM ", "@rem "],
    ..crate::lang::DEFAULT
};

/// `c` 的元数据。
pub(in crate::lang) static C: Language = Language {
    id: "c",
    name: "C",
    extensions: &["c", "h"],
    limn: Some(limn::lang::c),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    string_prefixes: &["L", "u", "u8"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `caddy` 的元数据。
pub(in crate::lang) static CADDY: Language = Language {
    id: "caddy",
    name: "Caddyfile",
    extensions: &["caddyfile"],
    file_names: &["Caddyfile"],
    name_prefixes: &["Caddyfile."],
    limn: Some(limn::lang::caddy),
    line_comments: &["#"],
    backtick_string: true,
    indent_after: &['{'],
    indent_unit: "\t",
    ..crate::lang::DEFAULT
};

/// `cangjie` 的元数据。
pub(in crate::lang) static CANGJIE: Language = Language {
    id: "cangjie",
    name: "Cangjie",
    extensions: &["cj"],
    limn: Some(limn::lang::cangjie),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    single_quote_string: true,
    triple_quotes: true,
    string_prefixes: &["r", "b"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `clojure` 的元数据。
pub(in crate::lang) static CLOJURE: Language = Language {
    id: "clojure",
    name: "Clojure",
    extensions: &["clj", "cljs", "cljc", "edn", "bb"],
    interpreters: &["clojure", "bb"],
    limn: Some(limn::lang::clojure),
    line_comments: &[";"],
    name_chars: &['-', '*', '!', '?', '<', '>', '=', '+'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `cmake` 的元数据。
pub(in crate::lang) static CMAKE: Language = Language {
    id: "cmake",
    name: "CMake",
    extensions: &["cmake"],
    file_names: &["CMakeLists.txt", "CMakeCache.txt"],
    limn: Some(limn::lang::cmake),
    ignore_case: true,
    line_comments: &["#"],
    long_brackets: Some("#"),
    indent_after: &['('],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `codeowners` 的元数据。
pub(in crate::lang) static CODEOWNERS: Language = Language {
    id: "codeowners",
    name: "CODEOWNERS",
    file_names: &["CODEOWNERS"],
    limn: Some(limn::lang::codeowners),
    line_comments: &["#"],
    ..crate::lang::DEFAULT
};

/// `common-lisp` 的元数据。
pub(in crate::lang) static COMMON_LISP: Language = Language {
    id: "common-lisp",
    name: "Common Lisp",
    extensions: &["lisp", "lsp", "cl", "asd"],
    limn: Some(limn::lang::lisp),
    line_comments: &[";"],
    block_comments: &[("#|", "|#")],
    nested_comments: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `cpp` 的元数据。
pub(in crate::lang) static CPP: Language = Language {
    id: "cpp",
    name: "C++",
    extensions: &[
        "cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++", "inl", "ipp", "tpp", "ixx", "cppm",
        "cu", "cuh", "ino",
    ],
    limn: Some(limn::lang::cpp),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    string_prefixes: &["L", "u", "u8", "R", "LR", "uR", "u8R"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `csharp` 的元数据。
pub(in crate::lang) static CSHARP: Language = Language {
    id: "csharp",
    name: "C#",
    extensions: &["cs", "csx"],
    limn: Some(limn::lang::cs),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `css` 的元数据。
pub(in crate::lang) static CSS: Language = Language {
    id: "css",
    name: "CSS",
    extensions: &["css"],
    limn: Some(limn::lang::css),
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    names_in_strings: true,
    name_chars: &['-'],
    name_sigils: &['-'],
    indent_after: &['{'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `csv` 的元数据。
pub(in crate::lang) static CSV: Language = Language {
    id: "csv",
    name: "CSV",
    extensions: &["csv"],
    limn: Some(limn::lang::plain),
    ..crate::lang::DEFAULT
};

/// `cue` 的元数据。
pub(in crate::lang) static CUE: Language = Language {
    id: "cue",
    name: "CUE",
    extensions: &["cue"],
    limn: Some(limn::lang::cue),
    line_comments: &["//"],
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    indent_unit: "\t",
    ..crate::lang::DEFAULT
};

/// `d` 的元数据。
pub(in crate::lang) static D: Language = Language {
    id: "d",
    name: "D",
    extensions: &["d", "di"],
    interpreters: &["rdmd"],
    line_comments: &["//"],
    block_comments: &[("/*", "*/"), ("/+", "+/")],
    nested_comments: true,
    backtick_string: true,
    string_prefixes: &["r", "x", "q"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `dart` 的元数据。
pub(in crate::lang) static DART: Language = Language {
    id: "dart",
    name: "Dart",
    extensions: &["dart"],
    interpreters: &["dart"],
    limn: Some(limn::lang::dart),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    single_quote_string: true,
    triple_quotes: true,
    string_prefixes: &["r"],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `device-tree` 的元数据。
pub(in crate::lang) static DEVICE_TREE: Language = Language {
    id: "device-tree",
    name: "Device Tree",
    extensions: &["dts", "dtsi"],
    limn: Some(limn::lang::dts),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    name_chars: &[',', '-', '+', '.', '#', '?'],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `diff` 的元数据。
pub(in crate::lang) static DIFF: Language = Language {
    id: "diff",
    name: "Diff",
    extensions: &["diff", "patch"],
    limn: Some(limn::lang::diff),
    ..crate::lang::DEFAULT
};

/// `dockerfile` 的元数据。
pub(in crate::lang) static DOCKERFILE: Language = Language {
    id: "dockerfile",
    name: "Dockerfile",
    extensions: &["dockerfile"],
    file_names: &["Dockerfile", "Containerfile"],
    name_prefixes: &["Dockerfile.", "Containerfile."],
    limn: Some(limn::lang::docker),
    line_comments: &["#"],
    single_quote_string: true,
    backtick_string: true,
    indent_after: &['{'],
    ..crate::lang::DEFAULT
};

/// `dotenv` 的元数据。
pub(in crate::lang) static DOTENV: Language = Language {
    id: "dotenv",
    name: "Dotenv",
    extensions: &["env"],
    name_prefixes: &[".env."],
    limn: Some(limn::lang::dotenv),
    line_comments: &["#"],
    single_quote_string: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `elixir` 的元数据。
pub(in crate::lang) static ELIXIR: Language = Language {
    id: "elixir",
    name: "Elixir",
    extensions: &["ex", "exs"],
    file_names: &["mix.lock"],
    interpreters: &["elixir"],
    limn: Some(limn::lang::elixir),
    capitalized_types: true,
    line_comments: &["#"],
    single_quote_string: true,
    triple_quotes: true,
    name_suffixes: &['?', '!'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `elm` 的元数据。
pub(in crate::lang) static ELM: Language = Language {
    id: "elm",
    name: "Elm",
    extensions: &["elm"],
    limn: Some(limn::lang::elm),
    capitalized_types: true,
    line_comments: &["--"],
    block_comments: &[("{-", "-}")],
    nested_comments: true,
    single_quote_string: true,
    triple_quotes: true,
    indent_after: &['=', '(', '[', '{'],
    ..crate::lang::DEFAULT
};

/// `erlang` 的元数据。
pub(in crate::lang) static ERLANG: Language = Language {
    id: "erlang",
    name: "Erlang",
    extensions: &["erl", "hrl", "escript"],
    file_names: &["rebar.config", "rebar.lock"],
    interpreters: &["escript"],
    limn: Some(limn::lang::erlang),
    line_comments: &["%"],
    single_quote_string: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};
