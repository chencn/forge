//! 各语言的高亮快照：`languages/tests/<id>/` 中的每个输入文件对应一个 `.tokens` 快照。
//!
//! `?` 标出暂不比较的字符列。该范围之外的文字和着色仍须匹配。
//! 设置环境变量 `WINC_SYNTAX_BLESS=1`（或运行 `cargo xtask syntax --bless`）重写快照。

use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;
use std::path::Path;

use crate::{Highlighter, lang};
use ropey::Rope;

/// 读取快照中暂不比较的字符列。
fn exclusions(expected: &str) -> BTreeMap<usize, Vec<Range<usize>>> {
    let mut rows = BTreeMap::<usize, Vec<Range<usize>>>::new();
    let mut row = 0;
    for line in expected.lines() {
        let Some((number, field)) = line.split_once(" | ") else {
            continue;
        };
        if let Ok(number) = number.trim().parse() {
            row = number;
        } else {
            let marks = field.trim_start_matches(' ');
            if marks.starts_with('?') {
                assert!(row > 0 && marks.bytes().all(|b| b == b'?'));
                let start = field.len() - marks.len();
                rows.entry(row).or_default().push(start..field.len());
            }
        }
    }
    rows
}

/// 用编辑器的高亮入口生成快照，并保留暂不比较的范围。
pub(crate) fn snapshot(highlighter: &mut Highlighter, text: &str, expected: &str) -> String {
    let mut out = String::new();
    let rope = Rope::from_str(text);
    let mut tokens = Vec::new();
    let exclusions = exclusions(expected);
    for (n, line) in text.lines().enumerate() {
        highlighter.tokens(&rope, n, &mut tokens);
        let _ = writeln!(out, "{:>3} | {line}", n + 1);
        let excluded = exclusions.get(&(n + 1)).map_or(&[][..], Vec::as_slice);
        for t in &tokens {
            let kind = format!("{:?}", t.kind).to_lowercase();
            let mut write = |start, end| {
                if start < end {
                    let _ = writeln!(
                        out,
                        "    | {}{} {kind}",
                        " ".repeat(start),
                        "^".repeat(end - start)
                    );
                }
            };
            let mut start = t.start;
            for range in excluded {
                if range.end > start && range.start < t.end {
                    write(start, range.start);
                    start = range.end;
                }
            }
            write(start, t.end);
        }
        for range in excluded {
            assert!(range.end <= line.chars().count());
            let _ = writeln!(
                out,
                "    | {}{}",
                " ".repeat(range.start),
                "?".repeat(range.len())
            );
        }
    }
    out
}

#[test]
fn languages_match_their_snapshots() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("languages/tests");
    let bless = std::env::var_os("WINC_SYNTAX_BLESS").is_some();
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let mut checked = 0;
    for dir in dirs {
        let id = dir.file_name().unwrap().to_string_lossy().into_owned();
        let language = lang::by_id(&id).unwrap_or_else(|| panic!("no language `{id}`"));
        assert!(language.has_highlighting(), "`{id}` has no rules");
        if crate::runtime::has_builtin_rules(language.id) {
            crate::runtime::builtin().select_now(language.id);
        }
        let mut highlighter = Highlighter::new(language);
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for file in files
            .iter()
            .filter(|f| f.extension().is_none_or(|e| e != "tokens"))
        {
            let text = std::fs::read_to_string(file).unwrap();
            let expected_path = file.with_file_name(format!(
                "{}.tokens",
                file.file_name().unwrap().to_string_lossy()
            ));
            let expected = std::fs::read_to_string(&expected_path).unwrap_or_default();
            let actual = snapshot(&mut highlighter, &text, &expected);
            if bless {
                std::fs::write(&expected_path, &actual).unwrap();
            } else {
                assert!(
                    expected == actual,
                    "{} differs from its snapshot; run `cargo xtask syntax --bless`",
                    file.display()
                );
            }
            checked += 1;
        }
    }
    assert!(checked > 0);
}
