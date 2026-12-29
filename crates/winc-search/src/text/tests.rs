//! 编码识别与解码的测试：BOM、不带 BOM 的 UTF-16、合法与损坏的 UTF-8、按地区猜测旧编码、无法
//! 表示的字符。

use super::*;

/// 不带 BOM 的 UTF-16 按 NUL 的位置认出字节序，可以夹着中文。解码后不是文字的不认。
#[test]
fn utf16_without_a_bom_is_recognized_by_its_nuls() {
    let unmarked = |text: &str, encoding| encode(text, encoding).unwrap()[2..].to_vec();
    for encoding in [Encoding::Utf16Le, Encoding::Utf16Be] {
        for text in ["plain ok\n", "12:00 一处错误 [E] failed\n"] {
            let bytes = unmarked(text, encoding);
            assert_eq!(utf16_unmarked(&bytes), Some(encoding));
            assert!(utf16_text(&bytes) && !crate::looks_binary(&bytes));
            let decoded = decode(&bytes);
            assert_eq!((decoded.encoding, decoded.text.as_ref()), (encoding, text));
        }
    }
    assert_eq!(utf16_unmarked(b"\x01\0\x02\0\x03\0"), None);
    assert_eq!(utf16_unmarked(b"abc"), None);
    assert_eq!(utf16_unmarked(&[1, 0, 2]), None);
    assert_eq!(utf16_unmarked(b"MZ\x90\x00\x03\x00\x00\x00"), None);
    assert!(crate::looks_binary(b"MZ\x90\x00\x03\x00\x00\x00"));
    // 夹着成段 NUL 的日志是文字，以 NUL 分隔的列表不是。
    assert!(!crate::looks_binary(&[b"start\n", &[0; 64][..]].concat()));
    assert!(crate::looks_binary(b"a.txt\0b.txt\0c\n"));
}

/// 编码时保留相同显示行各自不同的 Unicode 转义写法。
#[test]
fn unicode_escape_saving_preserves_duplicate_line_spellings() {
    let original = "greeting=\\u4F60\ngreeting=\\u4f60\n";
    let (shown, encoding, origin) = unicode_escapes_view(original, Encoding::Utf8, None).unwrap();
    assert_eq!(
        encode_with(&shown, encoding, Some(&origin)).unwrap(),
        original.as_bytes()
    );
}

#[test]
fn legacy_encodings_are_guessed_and_written_back() {
    let samples = [
        (
            "你好，世界。这是一段用来猜编码的中文，里面有足够多的汉字。\n",
            encoding_rs::GBK,
        ),
        (
            "這是一段繁體中文的文字，用來測試編碼的猜測是否正確。\n",
            encoding_rs::BIG5,
        ),
        (
            "これは日本語の文章です。エンコーディングを推測します。\n",
            encoding_rs::SHIFT_JIS,
        ),
        (
            "Ceci est un texte français avec des accents : é, è, à, ç.\n",
            encoding_rs::WINDOWS_1252,
        ),
    ];
    for (text, codec) in samples {
        let (bytes, _, errors) = codec.encode(text);
        assert!(!errors);
        let decoded = decode(&bytes);
        let Encoding::Legacy(guess) = decoded.encoding else {
            panic!("{text} 没认出来：{:?}", decoded.encoding);
        };
        assert_eq!(decoded.text, text, "{}", guess.name());
        // 写回后与原字节完全一致。
        assert_eq!(
            encode(&decoded.text, decoded.encoding).unwrap(),
            bytes.as_ref()
        );
    }
}

#[test]
fn streaming_detection_matches_whole_file_at_character_boundaries() {
    use std::io::{Read, Seek, Write};

    let mut file = winc_backend::local::scratch_file(&std::env::temp_dir()).unwrap();
    let mut unmarked = Encoding::Utf16Be
        .encode(&"ASCII heading\r\n".repeat(100))
        .unwrap();
    unmarked.drain(..2);
    let mut broken_wide = Encoding::Utf16Le.encode("好😀").unwrap();
    broken_wide.pop();
    let mut utf8 = vec![b'a'; DETECT_SAMPLE - 1];
    utf8.extend_from_slice("😀终".as_bytes());
    let mut damaged = UTF8_BOM.to_vec();
    damaged.extend_from_slice(b"a\xffb");
    let mut mostly = vec![0xff; 16];
    mostly.extend_from_slice("中".repeat(DETECT_SAMPLE).as_bytes());
    for bytes in [unmarked, broken_wide, utf8, damaged, mostly] {
        file.set_len(0).unwrap();
        file.rewind().unwrap();
        file.write_all(&bytes).unwrap();
        let expected = decode(&bytes);
        let handle = file.try_clone().unwrap().into();
        let dir = std::env::temp_dir();
        let result = decode_file(&handle, bytes.len() as u64, None, &dir, &|| Ok(())).unwrap();
        assert_eq!(result.encoding, expected.encoding);
        let text = match result.copy {
            Some(mut copy) => {
                let mut text = String::new();
                copy.read_to_string(&mut text).unwrap();
                text.strip_prefix('\u{feff}').unwrap().to_owned()
            }
            None => String::from_utf8_lossy(bytes.strip_prefix(&UTF8_BOM).unwrap_or(&bytes))
                .into_owned(),
        };
        assert_eq!(text, expected.text);
    }
}
