//! 位置换算测试，覆盖不同编码下的多代码单元字符与行尾位置。

use super::*;

/// 验证两种编码的往返换算、换行符边界和代理对内部的位置校验。
#[test]
fn encodings_round_trip_line_ends_and_unicode() {
    let text = Rope::from_str("中🙂a\r\n🦀b\r末\n");
    let all = [
        PositionEncoding::Utf32,
        PositionEncoding::Utf16,
        PositionEncoding::Utf8,
    ];
    for encoding in all {
        for offset in [0, 1, 2, 3, 5, 6, 7, 8, 9, 10] {
            let pos = encoding.position(&text, offset).unwrap();
            assert_eq!(encoding.offset(&text, pos), Some(offset));
        }
        assert_eq!(encoding.position(&text, 4), None);
        assert_eq!(
            encoding.offset(
                &text,
                Position {
                    line: 0,
                    character: 100
                }
            ),
            Some(3)
        );
        assert_eq!(
            encoding.offset(
                &text,
                Position {
                    line: 5,
                    character: 0
                }
            ),
            Some(10)
        );
    }
    assert_eq!(
        PositionEncoding::Utf16.position(&text, 2),
        Some(Position {
            line: 0,
            character: 3
        })
    );
    assert_eq!(
        PositionEncoding::Utf16.offset(
            &text,
            Position {
                line: 0,
                character: 2
            }
        ),
        None
    );
    assert_eq!(
        PositionEncoding::Utf32.position(&text, 2),
        Some(Position {
            line: 0,
            character: 2
        })
    );
    // 落在字符中间的字节列取该字符。
    let byte = |character| PositionEncoding::Utf8.offset(&text, Position { line: 0, character });
    assert_eq!((byte(2), byte(6), byte(7)), (Some(0), Some(1), Some(2)));
}
