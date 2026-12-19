//! Winc 内置的命名问题模式，以 `winc:` 开头的名称引用。

use std::sync::LazyLock;

use regex::Regex;

use super::{ProblemGroups, ProblemPattern};

/// 内置模式的写法：表达式与捕获组，组号为 0 表示没有该组。
struct Spec {
    regexp: &'static str,
    file: usize,
    line: usize,
    column: usize,
    severity: usize,
    message: usize,
    code: usize,
}

const fn spec(regexp: &'static str, groups: [usize; 6]) -> Spec {
    let [file, line, column, severity, message, code] = groups;
    Spec {
        regexp,
        file,
        line,
        column,
        severity,
        message,
        code,
    }
}

/// 各内置模式的名称与表达式。捕获组依次为文件、行、列、级别、说明、代码。
const SPECS: &[(&str, &[Spec])] = &[
    (
        "winc:gcc",
        &[spec(
            r"^(.+?):(\d+):(?:(\d+):)? (?:fatal |runtime )?(error|warning|note): (.*?)(?: \[(-W[^\]]+)\])?$",
            [1, 2, 3, 4, 5, 6],
        )],
    ),
    (
        "winc:rustc",
        &[
            spec(
                r"^(.+?):(\d+):(\d+): (error|warning)(?:\[([\w:]+)\])?: (.*)$",
                [1, 2, 3, 4, 6, 5],
            ),
            spec(r"^\s*(--> (.+?):(\d+):(\d+))$", [2, 3, 4, 0, 1, 0]),
            spec(
                r"^(thread '[^']*'(?: \(\d+\))? panicked) at (.+?):(\d+):(\d+):?$",
                [2, 3, 4, 0, 1, 0],
            ),
        ],
    ),
    (
        "winc:tsc",
        &[
            spec(
                r"^(.+?)\((\d+),(\d+)\): (error|warning) (TS\d+): (.*)$",
                [1, 2, 3, 4, 6, 5],
            ),
            spec(
                r"^(.+?):(\d+):(\d+) - (error|warning) (TS\d+): (.*)$",
                [1, 2, 3, 4, 6, 5],
            ),
        ],
    ),
    (
        "winc:go",
        &[
            spec(
                r"^(?:vet: )?(\S.*?\.go):(\d+):(?:(\d+):)? (.*)$",
                [1, 2, 3, 0, 4, 0],
            ),
            spec(r"^\s+(\S+\.go):(\d+): (.*)$", [1, 2, 0, 0, 3, 0]),
        ],
    ),
    (
        "winc:python",
        &[
            spec(
                r#"^\s*(File "([^<"][^"]*)", line (\d+)(?:, in .*)?)$"#,
                [2, 3, 0, 0, 1, 0],
            ),
            spec(
                r"^(.+?\.pyi?):(\d+):(?:(\d+):)? (error|warning|note): (.*?)(?:  \[([\w-]+)\])?$",
                [1, 2, 3, 4, 5, 6],
            ),
            spec(
                r"^(.+?\.pyi?):(\d+):(\d+): (([A-Z]+\d+) .*)$",
                [1, 2, 3, 0, 4, 5],
            ),
            // pytest 默认的回溯在最后一帧之后写出 `文件:行: 异常类名`。只认以大写字母开头的
            // 单个名称，回溯中其他帧的 `文件:行: in 函数` 和普通的输出不会相符。
            spec(r"^(.+?\.py):(\d+): ([A-Z]\w*)$", [1, 2, 0, 0, 3, 0]),
        ],
    ),
];

/// 编译后的内置模式。
static BUILTIN: LazyLock<Vec<(&'static str, Vec<ProblemPattern>)>> = LazyLock::new(|| {
    let optional = |group: usize| (group != 0).then_some(group);
    SPECS
        .iter()
        .map(|(name, specs)| {
            let patterns = specs
                .iter()
                .map(|spec| ProblemPattern {
                    regexp: Regex::new(spec.regexp).expect("内置问题模式的表达式有效"),
                    groups: ProblemGroups {
                        file: spec.file,
                        line: spec.line,
                        column: optional(spec.column),
                        end_line: None,
                        end_column: None,
                        severity: optional(spec.severity),
                        message: spec.message,
                        code: optional(spec.code),
                    },
                })
                .collect();
            (*name, patterns)
        })
        .collect()
});

/// 返回名为 `name` 的内置模式。
pub(super) fn get(name: &str) -> Option<&'static [ProblemPattern]> {
    BUILTIN
        .iter()
        .find(|(builtin, _)| *builtin == name)
        .map(|(_, patterns)| patterns.as_slice())
}

/// 内置模式的名称。
pub(super) fn names() -> impl Iterator<Item = &'static str> {
    SPECS.iter().map(|(name, _)| *name)
}
