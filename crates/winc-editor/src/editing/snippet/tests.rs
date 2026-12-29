use super::*;

fn expand(source: &str) -> Expansion {
    Snippet::parse(source).expand("", "    ", "\n", |_| Variable::Unknown)
}

#[test]
fn snippet_preserves_malformed_text_and_escaped_metacharacters() {
    let source = r"\$1 \} \\ $ ${ ${2|broken} ${1:unclosed $4";
    let expansion = expand(source);
    assert_eq!(expansion.text, r"$1 } \ $ ${ ${2|broken} ${1:unclosed ");
    assert_eq!(expansion.stops[0].number, 4);
    let expansion = expand(&"${1:".repeat(2000));
    assert_eq!(expansion.text, "${1:".repeat(2000));
}

#[test]
fn snippet_expansion_stops_growing_at_its_limits() {
    // 每一层的默认内容引用下一层两次，不设上限时展开量是 2 的层数次方。
    let nested = (1..40).fold("x".to_owned(), |inner, n| format!("${{{n}:{inner}}}${n}"));
    for source in [nested.clone(), nested.replace('x', &"x".repeat(1000))] {
        let expanded = expand(&source);
        assert!(expanded.text.len() < 4 << 20, "{}", expanded.text.len());
        assert!(expanded.stops.len() < 4000, "{}", expanded.stops.len());
    }
    let big_indent = " ".repeat(4096);
    let many_lines = format!("a{}", "\nb".repeat(1000));
    let indented =
        Snippet::parse(&many_lines).expand(&big_indent, "    ", "\n", |_| Variable::Unknown);
    assert!(indented.text.len() <= 1 << 20, "{}", indented.text.len());
    let many_choices: String = (1..=20)
        .map(|n| format!("${{{n}|{}|}}", "opt".repeat(2000)))
        .collect();
    let choices = expand(&many_choices);
    let choice_bytes: usize = choices
        .stops
        .iter()
        .flat_map(|s| &s.choices)
        .map(String::len)
        .sum();
    assert!(choice_bytes <= 64 * 1024, "{choice_bytes}");
}

#[test]
fn snippet_reports_variables_that_exceed_the_text_limit() {
    let value = "x".repeat(1 << 20);
    for source in ["$NAME", "${NAME/x/y/}"] {
        let expand = |value: &str| {
            Snippet::parse(source).expand("", "    ", "\n", |_| Variable::Value(value.to_owned()))
        };
        assert!(!expand(&value).truncated, "{source}");
        assert!(expand(&format!("{value}x")).truncated, "{source}");
    }
}
