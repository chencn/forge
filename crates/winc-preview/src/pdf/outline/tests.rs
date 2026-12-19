//! 目录读取的测试：测试用的 PDF 由代码生成，覆盖交叉引用表、交叉引用流和对象流、各种标题编码、
//! 按名字查目标位置，以及损坏、循环、加密的文件。

use super::*;

/// 把对象（对象号、内容）写成 PDF，交叉引用表的偏移按 `offsets` 改写后的结果（测试损坏的表）。
fn build(objects: &[(u32, &str)], trailer: &str, shift: isize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let size = objects.iter().map(|(n, _)| *n).max().unwrap_or(0) + 1;
    let mut offsets = vec![None; size as usize];
    for (n, body) in objects {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in &offsets[1..] {
        let line = match offset {
            Some(at) => format!("{:010} 00000 n \n", (*at as isize + shift).max(0)),
            None => "0000000000 65535 f \n".to_owned(),
        };
        out.extend_from_slice(line.as_bytes());
    }
    out.extend_from_slice(format!("trailer\n{trailer}\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// 三页、两层页树的文档：页对象号 10、11、12，目录从对象 20 起由 `items` 给出。
fn book(items: &[(u32, &str)], extra: &[(u32, &str)], catalog_extra: &str) -> Vec<(u32, String)> {
    let mut objects = vec![
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R {catalog_extra} >>"),
        ),
        (
            2,
            "<< /Type /Pages /Kids [4 0 R 12 0 R] /Count 3 >>".to_owned(),
        ),
        (3, "<< /Type /Outlines /First 20 0 R >>".to_owned()),
        (
            4,
            "<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 >>".to_owned(),
        ),
        (10, "<< /Type /Page /Parent 4 0 R >>".to_owned()),
        (11, "<< /Type /Page /Parent 4 0 R >>".to_owned()),
        (12, "<< /Type /Page /Parent 2 0 R >>".to_owned()),
    ];
    objects.extend(
        items
            .iter()
            .chain(extra)
            .map(|(n, b)| (*n, (*b).to_owned())),
    );
    objects
}

fn pdf(objects: &[(u32, String)], trailer: &str) -> Vec<u8> {
    let borrowed: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
    build(&borrowed, trailer, 0)
}

fn item(title: &str, level: usize, page: Option<usize>) -> OutlineItem {
    OutlineItem {
        title: title.to_owned(),
        level,
        page,
        top: None,
    }
}

#[test]
fn malformed_files_yield_no_outline() {
    // 互相指向的两条只各读一次。
    let looped = book(
        &[
            (20, "<< /Title (A) /Next 21 0 R >>"),
            (21, "<< /Title (B) /Next 20 0 R /First 20 0 R >>"),
        ],
        &[],
        "",
    );
    let items = outline(&pdf(&looped, "<< /Size 22 /Root 1 0 R >>"));
    assert_eq!(items, [item("A", 0, None), item("B", 0, None)]);

    // 名字树的节点把自己列为下级：每个节点只查一次，找不到名字时目录项没有页码。
    let cyclic = book(
        &[(20, "<< /Title (A) /Dest (missing) >>")],
        &[(30, "<< /Kids [30 0 R 30 0 R] >>")],
        "/Names << /Dests 30 0 R >>",
    );
    let items = outline(&pdf(&cyclic, "<< /Size 31 /Root 1 0 R >>"));
    assert_eq!(items, [item("A", 0, None)]);

    // 加密的文件不读目录。
    let encrypted = book(
        &[(20, "<< /Title (Secret) >>")],
        &[(40, "<< /Filter /Standard >>")],
        "",
    );
    let trailer = "<< /Size 41 /Root 1 0 R /Encrypt 40 0 R >>";
    assert!(outline(&pdf(&encrypted, trailer)).is_empty());

    // 不是 PDF、截断的、只有开头的文件都只是没有目录。
    let whole = pdf(
        &book(&[(20, "<< /Title (X) >>")], &[], ""),
        "<< /Size 21 /Root 1 0 R >>",
    );
    for bytes in [
        &b"not a pdf"[..],
        &whole[..whole.len() / 2],
        b"%PDF-1.7\n",
        b"%PDF-1.7\n1 0 obj << /A [[[[[",
    ] {
        assert!(outline(bytes).is_empty());
    }
}
