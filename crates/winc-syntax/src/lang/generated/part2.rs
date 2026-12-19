//! 由 `cargo xtask syntax` 根据 `languages/` 中的定义生成，不要手动修改。

use crate::lang::Language;

/// `fortran` 的元数据。
pub(in crate::lang) static FORTRAN: Language = Language {
    id: "fortran",
    name: "Fortran",
    extensions: &["f90", "f95", "f03", "f08", "f18", "f", "for", "f77"],
    limn: Some(limn::lang::fortran),
    ignore_case: true,
    line_comments: &["!"],
    single_quote_string: true,
    indent_after: &['('],
    ..crate::lang::DEFAULT
};

/// `fsharp` 的元数据。
pub(in crate::lang) static FSHARP: Language = Language {
    id: "fsharp",
    name: "F#",
    extensions: &["fs", "fsi", "fsx"],
    limn: Some(limn::lang::fsharp),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("(*", "*)")],
    nested_comments: true,
    triple_quotes: true,
    name_chars: &['\''],
    ..crate::lang::DEFAULT
};

/// `gdscript` 的元数据。
pub(in crate::lang) static GDSCRIPT: Language = Language {
    id: "gdscript",
    name: "GDScript",
    extensions: &["gd"],
    limn: Some(limn::lang::gdscript),
    capitalized_types: true,
    line_comments: &["#"],
    single_quote_string: true,
    triple_quotes: true,
    indent_after: &[':', '{', '(', '['],
    indent_unit: "\t",
    ..crate::lang::DEFAULT
};

/// `gitattributes` 的元数据。
pub(in crate::lang) static GITATTRIBUTES: Language = Language {
    id: "gitattributes",
    name: "Git Attributes",
    file_names: &[".gitattributes"],
    limn: Some(limn::lang::gitattributes),
    line_comments: &["#"],
    ..crate::lang::DEFAULT
};

/// `gleam` 的元数据。
pub(in crate::lang) static GLEAM: Language = Language {
    id: "gleam",
    name: "Gleam",
    extensions: &["gleam"],
    limn: Some(limn::lang::gleam),
    capitalized_types: true,
    line_comments: &["//"],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `glsl` 的元数据。
pub(in crate::lang) static GLSL: Language = Language {
    id: "glsl",
    name: "GLSL",
    extensions: &["glsl", "vert", "frag", "geom", "tesc", "tese", "comp"],
    limn: Some(limn::lang::glsl),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `go` 的元数据。
pub(in crate::lang) static GO: Language = Language {
    id: "go",
    name: "Go",
    extensions: &["go"],
    limn: Some(limn::lang::go),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    backtick_string: true,
    indent_after: &['{', '(', '['],
    indent_unit: "\t",
    ..crate::lang::DEFAULT
};

/// `graphql` 的元数据。
pub(in crate::lang) static GRAPHQL: Language = Language {
    id: "graphql",
    name: "GraphQL",
    extensions: &["graphql", "gql", "graphqls"],
    limn: Some(limn::lang::graphql),
    capitalized_types: true,
    line_comments: &["#"],
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `groovy` 的元数据。
pub(in crate::lang) static GROOVY: Language = Language {
    id: "groovy",
    name: "Groovy",
    extensions: &["groovy", "gradle"],
    file_names: &["Jenkinsfile"],
    name_prefixes: &["Jenkinsfile."],
    interpreters: &["groovy"],
    limn: Some(limn::lang::groovy),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `handlebars` 的元数据。
pub(in crate::lang) static HANDLEBARS: Language = Language {
    id: "handlebars",
    name: "Handlebars",
    extensions: &["hbs", "handlebars", "mustache"],
    limn: Some(limn::lang::handlebars),
    block_comments: &[("{{!--", "--}}"), ("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `haskell` 的元数据。
pub(in crate::lang) static HASKELL: Language = Language {
    id: "haskell",
    name: "Haskell",
    extensions: &["hs", "hs-boot", "hsc"],
    interpreters: &["runhaskell", "runghc"],
    limn: Some(limn::lang::haskell),
    capitalized_types: true,
    line_comments: &["--"],
    block_comments: &[("{-", "-}")],
    nested_comments: true,
    name_chars: &['\''],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `hcl` 的元数据。
pub(in crate::lang) static HCL: Language = Language {
    id: "hcl",
    name: "HCL",
    extensions: &["tf", "tfvars", "hcl", "nomad", "tftest"],
    file_names: &[".terraformrc", "terraform.rc"],
    limn: Some(limn::lang::hcl),
    line_comments: &["#", "//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `hlsl` 的元数据。
pub(in crate::lang) static HLSL: Language = Language {
    id: "hlsl",
    name: "HLSL",
    extensions: &["hlsl", "hlsli", "fx", "fxh"],
    limn: Some(limn::lang::hlsl),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `html` 的元数据。
pub(in crate::lang) static HTML: Language = Language {
    id: "html",
    name: "HTML",
    extensions: &["html", "htm", "xhtml"],
    limn: Some(limn::lang::html),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `http` 的元数据。
pub(in crate::lang) static HTTP: Language = Language {
    id: "http",
    name: "HTTP",
    extensions: &["http", "rest"],
    limn: Some(limn::lang::http),
    line_comments: &["#", "//"],
    indent_after: &['{', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `ignore` 的元数据。
pub(in crate::lang) static IGNORE: Language = Language {
    id: "ignore",
    name: "Ignore",
    file_names: &[
        ".gitignore",
        ".dockerignore",
        ".npmignore",
        ".prettierignore",
        ".eslintignore",
        ".stylelintignore",
        ".hgignore",
        ".containerignore",
    ],
    limn: Some(limn::lang::gitignore),
    line_comments: &["#"],
    ..crate::lang::DEFAULT
};

/// `ini` 的元数据。
pub(in crate::lang) static INI: Language = Language {
    id: "ini",
    name: "INI",
    extensions: &[
        "ini", "cfg", "conf", "desktop", "service", "inf", "tscn", "tres",
    ],
    file_names: &[
        ".editorconfig",
        ".gitconfig",
        ".gitmodules",
        ".npmrc",
        ".pylintrc",
        ".flake8",
        ".coveragerc",
        "project.godot",
    ],
    limn: Some(limn::lang::ini),
    line_comments: &["#", ";"],
    single_quote_string: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `jai` 的元数据。
pub(in crate::lang) static JAI: Language = Language {
    id: "jai",
    name: "Jai",
    extensions: &["jai"],
    limn: Some(limn::lang::jai),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `java` 的元数据。
pub(in crate::lang) static JAVA: Language = Language {
    id: "java",
    name: "Java",
    extensions: &["java"],
    limn: Some(limn::lang::java),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `javascript` 的元数据。
pub(in crate::lang) static JAVASCRIPT: Language = Language {
    id: "javascript",
    name: "JavaScript",
    extensions: &["js", "mjs", "cjs", "jsx"],
    interpreters: &["node", "nodejs", "deno", "bun"],
    limn: Some(limn::lang::jsx),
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

/// `jinja` 的元数据。
pub(in crate::lang) static JINJA: Language = Language {
    id: "jinja",
    name: "Jinja",
    extensions: &["j2", "jinja", "jinja2"],
    limn: Some(limn::lang::jinja),
    block_comments: &[("{#", "#}"), ("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `jq` 的元数据。
pub(in crate::lang) static JQ: Language = Language {
    id: "jq",
    name: "jq",
    extensions: &["jq"],
    interpreters: &["jq"],
    limn: Some(limn::lang::jq),
    line_comments: &["#"],
    name_sigils: &['$'],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `json` 的元数据。
pub(in crate::lang) static JSON: Language = Language {
    id: "json",
    name: "JSON",
    extensions: &[
        "json",
        "jsonc",
        "json5",
        "jsonl",
        "ndjson",
        "geojson",
        "webmanifest",
        "code-workspace",
        "forge-project",
        "sublime-project",
    ],
    file_names: &[
        ".babelrc",
        ".eslintrc",
        ".prettierrc",
        ".jshintrc",
        ".swcrc",
        "composer.lock",
        "flake.lock",
    ],
    limn: Some(limn::lang::json),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `julia` 的元数据。
pub(in crate::lang) static JULIA: Language = Language {
    id: "julia",
    name: "Julia",
    extensions: &["jl"],
    interpreters: &["julia"],
    limn: Some(limn::lang::julia),
    capitalized_types: true,
    line_comments: &["#"],
    block_comments: &[("#=", "=#")],
    nested_comments: true,
    triple_quotes: true,
    string_prefixes: &["r", "b", "raw"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `justfile` 的元数据。
pub(in crate::lang) static JUSTFILE: Language = Language {
    id: "justfile",
    name: "Justfile",
    extensions: &["just"],
    file_names: &["justfile", "Justfile", ".justfile"],
    limn: Some(limn::lang::just),
    line_comments: &["#"],
    single_quote_string: true,
    backtick_string: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `kdl` 的元数据。
pub(in crate::lang) static KDL: Language = Language {
    id: "kdl",
    name: "KDL",
    extensions: &["kdl"],
    limn: Some(limn::lang::kdl),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    name_chars: &['-'],
    indent_after: &['{'],
    ..crate::lang::DEFAULT
};

/// `kotlin` 的元数据。
pub(in crate::lang) static KOTLIN: Language = Language {
    id: "kotlin",
    name: "Kotlin",
    extensions: &["kt", "kts"],
    interpreters: &["kotlin", "kscript"],
    limn: Some(limn::lang::kt),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `latex` 的元数据。
pub(in crate::lang) static LATEX: Language = Language {
    id: "latex",
    name: "LaTeX",
    extensions: &["tex", "ltx", "sty", "cls", "dtx"],
    limn: Some(limn::lang::tex),
    line_comments: &["%"],
    surround: &['$'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `lean` 的元数据。
pub(in crate::lang) static LEAN: Language = Language {
    id: "lean",
    name: "Lean",
    extensions: &["lean"],
    limn: Some(limn::lang::lean),
    capitalized_types: true,
    line_comments: &["--"],
    block_comments: &[("/-", "-/")],
    nested_comments: true,
    name_chars: &['\'', '!', '?'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `less` 的元数据。
pub(in crate::lang) static LESS: Language = Language {
    id: "less",
    name: "Less",
    extensions: &["less"],
    limn: Some(limn::lang::scss),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    names_in_strings: true,
    name_chars: &['-'],
    name_sigils: &['-', '@'],
    indent_after: &['{'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `liquid` 的元数据。
pub(in crate::lang) static LIQUID: Language = Language {
    id: "liquid",
    name: "Liquid",
    extensions: &["liquid"],
    limn: Some(limn::lang::liquid),
    block_comments: &[("{% comment %}", "{% endcomment %}"), ("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `llvm` 的元数据。
pub(in crate::lang) static LLVM: Language = Language {
    id: "llvm",
    name: "LLVM IR",
    extensions: &["ll"],
    limn: Some(limn::lang::llvm),
    line_comments: &[";"],
    name_chars: &['.'],
    name_sigils: &['%', '@'],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};
