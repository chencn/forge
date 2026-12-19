use super::destination;
use pulldown_cmark::{Event, Parser, Tag};

/// 写出的地址按 Markdown 读回来，要和原地址相同：地址以 `\` 结尾时不能吞掉右括号。
#[test]
fn a_destination_reads_back_unchanged() {
    for url in [r"img\a.png", r"C:\dir\", r"a\(1).png", "a(b).png"] {
        let text = format!("[x]({})", destination(url));
        let read = Parser::new(&text).find_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.into_string()),
            _ => None,
        });
        assert_eq!(read.as_deref(), Some(url), "{text}");
    }
}
