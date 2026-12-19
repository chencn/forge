//! `.properties` 按 Unicode 转义读写的测试：读入时显示字符，保存时写回转义且不改变含义。

use super::*;

/// 多个光标中有的选了文字、有的没有：只转换选中的部分。
#[test]
fn unicode_commands_convert_only_selections_when_some_cursors_select() {
    let mut doc = Document::from_text(DocumentId(1), "a=\\u4F60\nb=\\u597D\n");
    doc.set_selections(vec![Selection::new(0, 8), Selection::point(12)], 0);
    doc.execute(Command::UnescapeUnicode { whole: false }, 10, 4);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "a=你\nb=\\u597D\n");
}

/// 保存时不改变 `.properties` 的含义：ASCII 字符的转义（`\u0020` 是键中的空格）不换成字符；只用
/// `\r` 换行的文件逐行保留原来的写法；ISO-8859-1 的文件改选「Unicode 转义」保存仍按它存。
#[test]
fn unicode_escapes_keep_the_meaning_of_properties() {
    let dir = scratch("unicode-escapes-meaning");
    let edit = |name: &str, bytes: &[u8], at: usize, added: &str, choose: bool| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
        let shown = doc.text_range(0, usize::MAX).unwrap();
        if choose {
            assert!(doc.set_save_encoding(Encoding::UnicodeEscapes {
                lowercase: false,
                latin1: false,
            }));
        }
        let at = at.min(doc.text.end_pos());
        doc.apply(winc_core::edit::replace_selection(
            doc.text.rope().unwrap(),
            Selection::point(at),
            added,
            winc_core::EditKind::Other,
        ));
        doc.save().unwrap();
        (shown, doc.encoding, fs::read(&path).unwrap())
    };
    let utf8 = Encoding::UnicodeEscapes {
        lowercase: false,
        latin1: false,
    };
    let (shown, _, written) = edit(
        "ascii.properties",
        b"my\\u0020key=\\u4F60\\u003D\n",
        0,
        "x",
        false,
    );
    assert_eq!(shown, "my\\u0020key=你\\u003D\n");
    assert_eq!(written, b"xmy\\u0020key=\\u4F60\\u003D\n");

    let (shown, encoding, written) = edit(
        "cr.properties",
        "a=你\rb=\\u597D\rc=世\r".as_bytes(),
        usize::MAX,
        "d=家\r",
        false,
    );
    assert_eq!((shown.as_str(), encoding), ("a=你\rb=好\rc=世\r", utf8));
    assert_eq!(written, "a=你\rb=\\u597D\rc=世\rd=家\r".as_bytes());

    let (_, encoding, written) = edit(
        "latin1.properties",
        b"gr\xFC\xDF=\\u4F60\n",
        usize::MAX,
        "x=\u{e9}\n",
        true,
    );
    let latin1 = Encoding::UnicodeEscapes {
        lowercase: false,
        latin1: true,
    };
    assert_eq!(encoding, latin1);
    assert_eq!(written, b"gr\xFC\xDF=\\u4F60\nx=\xE9\n");

    // 不是合法 UTF-8 的文件改按「Unicode 转义」重新打开时按 ISO-8859-1 读，不变成只读。
    let path = dir.join("plain.properties");
    fs::write(&path, b"x=\xE9\n").unwrap();
    let mut doc = Document::open(DocumentId(2), path).unwrap();
    doc.reopen_with_encoding(utf8).unwrap();
    assert_eq!(doc.encoding, latin1);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "x=é\n");
    fs::remove_dir_all(&dir).unwrap();
}
