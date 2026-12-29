//! 由 `cargo xtask syntax` 根据 `languages/` 中的定义生成，不要手动修改。

use crate::lang::Language;

/// `yaml` 的元数据。
pub(in crate::lang) static YAML: Language = Language {
    id: "yaml",
    name: "YAML",
    extensions: &["yaml", "yml"],
    file_names: &["yarn.lock", ".clang-format", ".clang-tidy", ".yamllint"],
    limn: Some(limn::lang::yaml),
    line_comments: &["#"],
    single_quote_string: true,
    indent_after: &[':'],
    indent_unit: "  ",
    ..crate::lang::DEFAULT
};

/// `zig` 的元数据。
pub(in crate::lang) static ZIG: Language = Language {
    id: "zig",
    name: "Zig",
    extensions: &["zig", "zon"],
    limn: Some(limn::lang::zig),
    capitalized_types: true,
    line_comments: &["//"],
    indent_after: &['{', '(', '['],
    ..crate::lang::DEFAULT
};
