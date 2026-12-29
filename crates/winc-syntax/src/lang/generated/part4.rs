//! 由 `cargo xtask syntax` 根据 `languages/` 中的定义生成，不要手动修改。

use crate::lang::Language;

/// `ruby` 的元数据。
pub(in crate::lang) static RUBY: Language = Language {
    id: "ruby",
    name: "Ruby",
    extensions: &["rb", "rake", "gemspec", "rbi", "podspec", "jbuilder"],
    file_names: &[
        "config.ru",
        "Gemfile",
        "Rakefile",
        "Podfile",
        "Vagrantfile",
        "Brewfile",
        "Fastfile",
        "Appfile",
        "Guardfile",
        "Capfile",
        "Dangerfile",
        "Steepfile",
    ],
    interpreters: &["ruby", "jruby"],
    limn: Some(limn::lang::rb),
    capitalized_types: true,
    line_comments: &["#"],
    block_comments: &[("=begin", "=end")],
    single_quote_string: true,
    backtick_string: true,
    name_sigils: &['@', '$'],
    name_suffixes: &['?', '!'],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `rust` 的元数据。
pub(in crate::lang) static RUST: Language = Language {
    id: "rust",
    name: "Rust",
    extensions: &["rs"],
    limn: Some(limn::lang::rs),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    string_prefixes: &["b", "r", "br", "c", "cr"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `sass` 的元数据。
pub(in crate::lang) static SASS: Language = Language {
    id: "sass",
    name: "Sass",
    extensions: &["sass"],
    limn: Some(limn::lang::sass),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    names_in_strings: true,
    name_chars: &['-'],
    name_sigils: &['-', '$'],
    indent_after: &['{'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `scala` 的元数据。
pub(in crate::lang) static SCALA: Language = Language {
    id: "scala",
    name: "Scala",
    extensions: &["scala", "sc"],
    interpreters: &["scala"],
    limn: Some(limn::lang::scala),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    triple_quotes: true,
    string_prefixes: &["s", "f", "raw"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `scheme` 的元数据。
pub(in crate::lang) static SCHEME: Language = Language {
    id: "scheme",
    name: "Scheme",
    extensions: &["scm", "ss", "sld", "rkt"],
    interpreters: &["guile", "racket"],
    limn: Some(limn::lang::scheme),
    line_comments: &[";"],
    block_comments: &[("#|", "|#")],
    nested_comments: true,
    name_chars: &['-', '*', '!', '?', '<', '>', '=', '+', '/'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `scss` 的元数据。
pub(in crate::lang) static SCSS: Language = Language {
    id: "scss",
    name: "SCSS",
    extensions: &["scss"],
    limn: Some(limn::lang::scss),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    names_in_strings: true,
    name_chars: &['-'],
    name_sigils: &['-', '$'],
    indent_after: &['{'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `shell` 的元数据。
pub(in crate::lang) static SHELL: Language = Language {
    id: "shell",
    name: "Shell",
    extensions: &["sh", "bash", "zsh", "ksh", "ash"],
    file_names: &[
        ".bashrc",
        ".bash_profile",
        ".bash_aliases",
        ".bash_logout",
        ".zshrc",
        ".zprofile",
        ".zshenv",
        ".zlogin",
        ".zlogout",
        ".profile",
        ".envrc",
        "PKGBUILD",
        "APKBUILD",
    ],
    interpreters: &["sh", "bash", "zsh", "ksh", "dash", "ash", "mksh"],
    limn: Some(limn::lang::bash),
    line_comments: &["#"],
    single_quote_string: true,
    backtick_string: true,
    indent_after: &['{'],
    ..crate::lang::DEFAULT
};

/// `solidity` 的元数据。
pub(in crate::lang) static SOLIDITY: Language = Language {
    id: "solidity",
    name: "Solidity",
    extensions: &["sol"],
    limn: Some(limn::lang::solidity),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `sparql` 的元数据。
pub(in crate::lang) static SPARQL: Language = Language {
    id: "sparql",
    name: "SPARQL",
    extensions: &["rq", "sparql"],
    limn: Some(limn::lang::sparql),
    ignore_case: true,
    line_comments: &["#"],
    single_quote_string: true,
    triple_quotes: true,
    name_sigils: &['?', '$'],
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `sql` 的元数据。
pub(in crate::lang) static SQL: Language = Language {
    id: "sql",
    name: "SQL",
    extensions: &["sql"],
    limn: Some(limn::lang::sql),
    ignore_case: true,
    line_comments: &["--"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    backtick_string: true,
    string_prefixes: &["N", "E", "X", "B"],
    indent_after: &['('],
    ..crate::lang::DEFAULT
};

/// `svelte` 的元数据。
pub(in crate::lang) static SVELTE: Language = Language {
    id: "svelte",
    name: "Svelte",
    extensions: &["svelte"],
    limn: Some(limn::lang::svelte),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `svg` 的元数据。
pub(in crate::lang) static SVG: Language = Language {
    id: "svg",
    name: "SVG",
    extensions: &["svg"],
    limn: Some(limn::lang::svg),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `swift` 的元数据。
pub(in crate::lang) static SWIFT: Language = Language {
    id: "swift",
    name: "Swift",
    extensions: &["swift"],
    interpreters: &["swift"],
    limn: Some(limn::lang::swift),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `tcl` 的元数据。
pub(in crate::lang) static TCL: Language = Language {
    id: "tcl",
    name: "Tcl",
    extensions: &["tcl", "tk"],
    interpreters: &["tclsh", "wish"],
    limn: Some(limn::lang::tcl),
    line_comments: &["#"],
    name_sigils: &['$'],
    indent_after: &['{', '['],
    ..crate::lang::DEFAULT
};

/// `thrift` 的元数据。
pub(in crate::lang) static THRIFT: Language = Language {
    id: "thrift",
    name: "Thrift",
    extensions: &["thrift"],
    limn: Some(limn::lang::thrift),
    line_comments: &["//", "#"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    indent_after: &['{', '(', '['],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `toml` 的元数据。
pub(in crate::lang) static TOML: Language = Language {
    id: "toml",
    name: "TOML",
    extensions: &["toml"],
    file_names: &[
        "Cargo.lock",
        "Pipfile",
        "poetry.lock",
        "uv.lock",
        "pdm.lock",
    ],
    limn: Some(limn::lang::toml),
    line_comments: &["#"],
    single_quote_string: true,
    triple_quotes: true,
    indent_after: &['[', '{'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `tsv` 的元数据。
pub(in crate::lang) static TSV: Language = Language {
    id: "tsv",
    name: "TSV",
    extensions: &["tsv", "tab"],
    limn: Some(limn::lang::plain),
    ..crate::lang::DEFAULT
};

/// `tsx` 的元数据。
pub(in crate::lang) static TSX: Language = Language {
    id: "tsx",
    name: "TSX",
    extensions: &["tsx"],
    limn: Some(limn::lang::tsx),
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

/// `typescript` 的元数据。
pub(in crate::lang) static TYPESCRIPT: Language = Language {
    id: "typescript",
    name: "TypeScript",
    extensions: &["ts", "mts", "cts"],
    interpreters: &["ts-node", "tsx"],
    limn: Some(limn::lang::ts),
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

/// `typst` 的元数据。
pub(in crate::lang) static TYPST: Language = Language {
    id: "typst",
    name: "Typst",
    extensions: &["typ"],
    limn: Some(limn::lang::typst),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `vala` 的元数据。
pub(in crate::lang) static VALA: Language = Language {
    id: "vala",
    name: "Vala",
    extensions: &["vala", "vapi"],
    limn: Some(limn::lang::vala),
    capitalized_types: true,
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    single_quote_string: true,
    triple_quotes: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `vb` 的元数据。
pub(in crate::lang) static VB: Language = Language {
    id: "vb",
    name: "Visual Basic",
    extensions: &["vb", "vbs", "bas"],
    limn: Some(limn::lang::vb),
    ignore_case: true,
    line_comments: &["'", "REM ", "rem ", "Rem "],
    indent_after: &['('],
    ..crate::lang::DEFAULT
};

/// `verilog` 的元数据。
pub(in crate::lang) static VERILOG: Language = Language {
    id: "verilog",
    name: "Verilog",
    extensions: &["v", "vh", "sv", "svh"],
    limn: Some(limn::lang::verilog),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `vhdl` 的元数据。
pub(in crate::lang) static VHDL: Language = Language {
    id: "vhdl",
    name: "VHDL",
    extensions: &["vhd", "vhdl"],
    limn: Some(limn::lang::vhdl),
    ignore_case: true,
    line_comments: &["--"],
    block_comments: &[("/*", "*/")],
    indent_after: &['('],
    ..crate::lang::DEFAULT
};

/// `vim` 的元数据。
pub(in crate::lang) static VIM: Language = Language {
    id: "vim",
    name: "Vim Script",
    extensions: &["vim"],
    file_names: &[
        ".vimrc", "_vimrc", ".gvimrc", "_gvimrc", ".exrc", "vimrc", "gvimrc",
    ],
    limn: Some(limn::lang::vim),
    line_comments: &["\""],
    single_quote_string: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `vue` 的元数据。
pub(in crate::lang) static VUE: Language = Language {
    id: "vue",
    name: "Vue",
    extensions: &["vue"],
    limn: Some(limn::lang::vue),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `wat` 的元数据。
pub(in crate::lang) static WAT: Language = Language {
    id: "wat",
    name: "WebAssembly Text",
    extensions: &["wat", "wast"],
    limn: Some(limn::lang::wat),
    line_comments: &[";;"],
    block_comments: &[("(;", ";)")],
    nested_comments: true,
    name_chars: &['.'],
    name_sigils: &['$'],
    indent_after: &['('],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `wgsl` 的元数据。
pub(in crate::lang) static WGSL: Language = Language {
    id: "wgsl",
    name: "WGSL",
    extensions: &["wgsl"],
    limn: Some(limn::lang::wgsl),
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested_comments: true,
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};

/// `wxml` 的元数据。
pub(in crate::lang) static WXML: Language = Language {
    id: "wxml",
    name: "WXML",
    extensions: &["wxml"],
    limn: Some(limn::lang::wxml),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `wxs` 的元数据。
pub(in crate::lang) static WXS: Language = Language {
    id: "wxs",
    name: "WXS",
    extensions: &["wxs"],
    limn: Some(limn::lang::js),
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

/// `wxss` 的元数据。
pub(in crate::lang) static WXSS: Language = Language {
    id: "wxss",
    name: "WXSS",
    extensions: &["wxss"],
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

/// `xml` 的元数据。
pub(in crate::lang) static XML: Language = Language {
    id: "xml",
    name: "XML",
    extensions: &[
        "xml",
        "plist",
        "xsd",
        "xsl",
        "xslt",
        "xaml",
        "axaml",
        "csproj",
        "fsproj",
        "vbproj",
        "vcxproj",
        "props",
        "targets",
        "nuspec",
        "resx",
        "storyboard",
        "xib",
        "xcscheme",
        "wsdl",
        "rss",
        "atom",
        "kml",
    ],
    limn: Some(limn::lang::xml),
    block_comments: &[("<!--", "-->")],
    names_in_strings: true,
    name_chars: &['-'],
    indent_after: &['{'],
    tag_indent: true,
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};
