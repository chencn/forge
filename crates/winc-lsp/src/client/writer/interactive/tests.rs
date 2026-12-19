//! 交互请求编码的测试。

use super::*;
use crate::json::Value;
use crate::{Diagnostic, DiagnosticTags, Severity};

/// 返回从 `line` 行 `start` 列到 `end` 列的协议范围。
fn span(line: usize, start: usize, end: usize) -> Range {
    Range {
        start: Position {
            line,
            character: start,
        },
        end: Position {
            line,
            character: end,
        },
    }
}

/// 代码操作的上下文按协议写回诊断的级别、来源、编号和标记。
#[test]
fn code_action_context_echoes_diagnostic_tags() {
    let diagnostic = Diagnostic {
        range: span(0, 3, 6),
        severity: Some(Severity::Hint),
        message: "unused import".into(),
        source: Some("rustc".into()),
        code: Some("unused_imports".into()),
        tags: DiagnosticTags {
            unnecessary: true,
            deprecated: true,
        },
    };
    let request = InteractiveRequest::Actions {
        range: span(0, 3, 3),
        diagnostics: vec![diagnostic.clone()],
    };
    let mut out = String::new();
    encode(&mut out, 7, "file:///a.rs", &request);
    let value = Value::parse(&out).unwrap();
    let item = value
        .field("params")
        .and_then(|params| params.field("context"))
        .and_then(|context| context.field("diagnostics"))
        .and_then(Value::array)
        .and_then(|mut items| items.next())
        .unwrap();
    assert_eq!(item.field("tags").unwrap().0, "[1,2]");
    assert_eq!(item.field("severity").unwrap().0, "4");
    assert_eq!(item.field("source").and_then(Value::text).unwrap(), "rustc");
    assert_eq!(
        item.field("code").and_then(Value::text).unwrap(),
        "unused_imports"
    );

    let mut plain = String::new();
    let request = InteractiveRequest::Actions {
        range: span(0, 3, 3),
        diagnostics: vec![Diagnostic {
            tags: DiagnosticTags::default(),
            ..diagnostic
        }],
    };
    encode(&mut plain, 8, "file:///a.rs", &request);
    assert!(!plain.contains("\"tags\""));
}
