use super::*;

#[test]
fn variables_exclude_text_that_shells_read_differently() {
    for (line, expected) in [
        ("echo ${file:path}", None),
        (r#"echo "$HOME" '${file:path}' $_x1 %s ^a !b"#, None),
        ("echo $(date) ${file:name}", Some("$(")),
        ("echo `date` ${file:name}", Some("`")),
        ("echo ${file:name} # note", Some("#")),
        (r"echo a\ b ${file:name}", Some(r"\\")),
        ("echo $((1 + ${file:line}))", Some("((")),
        ("(( x == ${file:line} ))", Some("((")),
        ("[[ a -eq ${file:line} ]]", Some("[[")),
        ("echo $'a' ${file:name}", Some("$'")),
        ("echo $${file:name}", Some("$")),
        ("echo $? ${file:name}", Some("$?")),
        ("a\n${file:name}", Some(r"\n")),
        ("a\r${file:name}", Some(r"\r")),
        ("echo \u{201c}a\u{201d} ${file:name}", Some("\u{201c}")),
        // 没有引用时命令行不受限制。
        ("echo `date` # $(a) \\", None),
    ] {
        assert_eq!(shell_forbidden(line).as_deref(), expected, "{line:?}");
    }
}
