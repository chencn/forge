//! 公式解析的测试：上下标、分式与根号、环境与多行公式排成的表格。

use super::*;

/// 在与后台线程相同大小（2 MB）的栈上解析并释放公式，返回最内层无法解析的原文。
///
/// 栈大小取后台解析线程的配置，用于复现深嵌套引起的栈溢出。
fn parse_on_small_stack(tex: String) -> Option<String> {
    fn error(node: &Node) -> Option<String> {
        match node {
            Node::Error(text) => Some(text.clone()),
            Node::Row(nodes) => nodes.iter().find_map(error),
            Node::Frac(a, b, ..) => error(a).or_else(|| error(b)),
            Node::Accent(_, n) | Node::Fenced(_, n, _) | Node::Style(_, n) => error(n),
            _ => None,
        }
    }
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || error(&parse(&tex)))
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn deep_nesting_stops_and_shows_the_rest_as_is() {
    // 回归：数万层 `{`、`\hat`、`\left(`、`\frac` 在解析和释放时栈溢出、进程中止。
    // 超过上限后必须返回错误节点，而不是继续下行递归。
    for tex in [
        format!("{}x", "{".repeat(50_000)),
        format!("{} x", "\\hat".repeat(50_000)),
        "\\left(".repeat(50_000),
        "\\frac{".repeat(50_000),
    ] {
        assert!(parse_on_small_stack(tex).is_some());
    }
    // 超过上限的部分原样显示为红色文字，未超过上限的部分正常解析。
    // 断言里的 50 来自 `MAX_DEPTH`：第 51 层起未解析，原文保留第 51 至 150 层的反括号。
    let rest = parse_on_small_stack(format!("{}x{}", "{".repeat(150), "}".repeat(150))).unwrap();
    assert_eq!(rest, format!("{}x{}", "{".repeat(50), "}".repeat(150)));
    assert_eq!(
        parse_on_small_stack(format!("{}x{}", "{".repeat(90), "}".repeat(90))),
        None
    );
}

#[test]
fn blockquote_math_array_position_text_escapes_and_scripted_mathbb() {
    let md = crate::markdown::parse("> $$\n> a\n> - b\n> $$\n");
    let crate::markdown::Block::Quote(_, inner) = &md.blocks[0] else {
        panic!("expected blockquote");
    };
    let crate::markdown::Block::Math(tex, _) = &inner[0] else {
        panic!("expected block math inside blockquote, got {:?}", inner);
    };
    assert!(tex.contains("- b"), "{tex}");

    let Node::Grid(grid) = parse(r"\begin{array}[t]{cc} a & b \\ c & d \end{array}") else {
        panic!("expected array grid");
    };
    assert_eq!(grid.align, vec!['c', 'c']);
    assert_eq!(grid.rows.len(), 2);
    assert_eq!(
        grid.rows[0][0],
        Node::Row(vec![Node::Sym("a".into(), Class::Ord, Font::Italic)])
    );

    assert_eq!(
        parse(r"\text{100\% \& \$}"),
        Node::Sym("100% & $".into(), Class::Ord, Font::Text)
    );

    let parsed_bb = parse(r"\mathbb{R^n}");
    let scripted = match &parsed_bb {
        Node::Row(items) if items.len() == 1 => &items[0],
        other => other,
    };
    let Node::Scripts(base, Some(sup), None) = scripted else {
        panic!("expected scripted double-struck R, got {parsed_bb:?}");
    };
    assert_eq!(**base, Node::Sym("ℝ".into(), Class::Ord, Font::Roman));
    assert_eq!(**sup, Node::Sym("n".into(), Class::Ord, Font::Italic));
}

#[test]
fn repeated_superscripts_and_primes_flatten_rows_on_small_stack() {
    for tex in [
        format!("a{}", "^1".repeat(5_000)),
        format!("a{}", " '".repeat(5_000)),
    ] {
        assert_eq!(parse_on_small_stack(tex), None);
    }
}
