//! 文档高亮的失效、回看范围与嵌入区域。

use ropey::Rope;

use super::*;

mod repairs;
pub(crate) mod snapshots;

#[test]
fn limn_cache_matches_fresh_scan_after_edits() {
    let language = detect("a.rs");
    let mut source = Rope::from_str("fn main() {\r\n\tlet 名字 = 1;\r\n\tlet y = 2;\r\n}\r\n");
    let mut highlighter = Highlighter::new(language);
    let check = |source: &Rope, highlighter: &mut Highlighter| {
        let fresh = highlight_block(highlighter.language(), &source.to_string());
        highlighter.prepare(source, source.len_lines() - 1);
        let mut tokens = Vec::new();
        for (line, expected) in fresh.iter().enumerate() {
            assert!(highlighter.known_tokens(line, &mut tokens));
            assert_eq!(&tokens, expected, "第 {line} 行");
        }
    };
    check(&source, &mut highlighter);
    let open = source.line_to_char(1) + 1;
    source.insert(open, "/* ");
    highlighter.invalidate_from(1);
    check(&source, &mut highlighter);
    assert_eq!(highlighter.known_quoted(2), Some(true));
    let close = source.line_to_char(2) + 1;
    source.insert(close, "*/ ");
    highlighter.invalidate_from(2);
    check(&source, &mut highlighter);
    assert_eq!(highlighter.known_quoted(2), Some(true));
    assert_eq!(highlighter.known_quoted(3), Some(false));
    assert!(
        highlight_block(language, &source.to_string())[2].contains(&Token {
            start: 4,
            end: 7,
            kind: TokenKind::Keyword,
        })
    );

    for (path, prefix, closing) in [
        ("a.rb", "%w#first\nsecond\nthird\n", "#\n"),
        ("a.ex", "~s|first\\\nsecond\\\nthird\\\n", "|\nvalue = 1\n"),
        (
            "a.rs",
            "let value = build::</*\nfirst\nsecond\n",
            "*/Type>();\n",
        ),
        (
            "a.js",
            "const func = (\n  first,\n  second\n",
            ") => first;\n",
        ),
    ] {
        let language = detect(path);
        let prefix = match path {
            "a.rb" => format!("{prefix}{}", "more\n".repeat(300)),
            "a.ex" => format!("{prefix}{}", "more\\\n".repeat(300)),
            _ => prefix.to_owned(),
        };
        let mut source = Rope::from_str(&prefix);
        let mut highlighter = Highlighter::new(language);
        let mut before = Vec::new();
        highlighter.tokens(&source, 0, &mut before);
        let line = source.len_lines() - 1;
        source.insert(source.len_chars(), closing);
        highlighter.invalidate_from(line);
        let expected = highlight_block(language, &source.to_string());
        if path == "a.ex" {
            assert_eq!(before, expected[0]);
            assert!(
                expected[line + 1]
                    .iter()
                    .any(|token| token.kind == TokenKind::Number)
            );
        } else {
            assert_ne!(before, expected[0], "{path}");
        }
        check(&source, &mut highlighter);
    }
}

#[test]
fn compound_extension_takes_the_file_before_its_last_extension() {
    let blade = LanguageDefinition {
        id: "blade".into(),
        name: "Blade".into(),
        extensions: vec!["blade.php".into()],
        ..LanguageDefinition::default()
    }
    .intern()
    .unwrap();
    let mut files = FileAssociations::default();
    assert!(files.insert("blade.php", false, blade));
    assert!(!files.insert("BLADE.php", false, detect("a.php")));
    let id = |name: &str| files.detect(name, "").id;
    assert_eq!(id("x.blade.php"), "blade");
    assert_eq!(id("X.BLADE.PHP"), "blade");
    assert_eq!(id("x.php"), detect("x.php").id);
    assert_eq!(id(".blade.php"), detect(".blade.php").id);
}

#[test]
fn user_extension_overrides_both_builtin_and_window_associations() {
    let original = detect("sample.m");
    let mut files = FileAssociations::default();
    files.insert("m", false, detect("a.rs"));
    set_extension_languages([("m", "MATLAB")]);
    let single = detect("sample.M");
    let project = files.detect("sample.m", "");
    set_extension_languages([]);
    assert_eq!((single.id, project.id), ("matlab", "matlab"));
    assert_eq!(detect("sample.m").id, original.id);
    assert_ne!(original.id, single.id);
}

#[test]
fn mode_line_names_the_language_only_without_a_known_file_name() {
    let id = |name: &str, first: &str| detect_with_first_line(name, first).id;
    assert_eq!(id("string", "// -*- C++ -*-"), "cpp");
    assert_eq!(
        id("tool", "# -*- mode: Python; coding: utf-8 -*-"),
        "python"
    );
    assert_eq!(id("tool", "# -*- coding: utf-8 -*-"), "text");
    assert_eq!(id("main.py", "// -*- C++ -*-"), "python");
}

#[test]
fn angular_component_html_uses_angular_grammar_without_affecting_html() {
    assert_eq!(detect("app.component.html").id, "angular");
    assert_eq!(detect("App.Component.HTML").id, "angular");
    assert_eq!(detect("index.html").id, "html");
    assert_eq!(detect("component.html").id, "html");

    let source = "@if (ok) { <div>{{ title }}</div> }";
    let has_if_keyword = |language| {
        highlight_block(language, source)[0]
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && &source[t.start..t.end] == "@if")
    };
    assert!(has_if_keyword(detect("app.component.html")));
    assert!(!has_if_keyword(detect("index.html")));
}
