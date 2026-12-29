//! macOS 下的无空格语种词边界切分：调用系统 `CoreFoundation` 的 `CFStringTokenizer`。

#![allow(unsafe_code)] // `CFStringTokenizer::new` 在 objc2-core-foundation 中标记为 unsafe

use objc2_core_foundation::{
    CFRange, CFString, CFStringTokenizer, kCFStringTokenizerUnitLineBreak,
};

/// 使用 macOS 内置 ICU 断行分词器返回 `text` 中的换行断点（UTF-8 字节偏移，升序）。
pub(super) fn raw_breaks(text: &str) -> Vec<usize> {
    let cf = CFString::from_str(text);
    let len = cf.length();
    if len <= 0 {
        return Vec::new();
    }
    let range = CFRange {
        location: 0,
        length: len,
    };
    // SAFETY: `cf` 是有效的 CFString，`range` 覆盖其完整 UTF-16 范围；`alloc` 与 `locale` 传
    // `None` 表示使用默认分配器并由系统按脚本自动识别语言。
    let Some(tokenizer) = (unsafe {
        CFStringTokenizer::new(
            None,
            Some(&cf),
            range,
            kCFStringTokenizerUnitLineBreak,
            None,
        )
    }) else {
        return Vec::new();
    };

    let mut breaks = Vec::new();
    let mut chars = text.char_indices();
    let mut utf16 = 0usize;
    let mut utf8 = 0usize;

    while !tokenizer.advance_to_next_token().is_empty() {
        let tok = tokenizer.current_token_range();
        if tok.location < 0 || tok.length <= 0 {
            continue;
        }
        let end16 = (tok.location + tok.length) as usize;
        while utf16 < end16 {
            let Some((byte, ch)) = chars.next() else {
                utf8 = text.len();
                break;
            };
            utf16 += ch.len_utf16();
            utf8 = byte + ch.len_utf8();
        }
        if utf16 == end16 && utf8 > 0 && utf8 < text.len() && breaks.last() != Some(&utf8) {
            breaks.push(utf8);
        }
    }

    breaks
}
