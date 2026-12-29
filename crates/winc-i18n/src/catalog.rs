//! 编译时嵌入的语言包（构建期 deflate 压缩，首次加载当前语言时解压）。
//!
//! 每种语言由一组 `.ftl` 文件组成，文件按界面领域划分，文件名见 [`FILES`]。

use crate::Locale;

include!(concat!(env!("OUT_DIR"), "/files.rs"));

/// 简体中文各 `.ftl` 以 `\0` 拼接后的 deflate 压缩数据。
const ZH_CN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/zh-CN.ftl.deflate"));
/// 繁体中文各 `.ftl` 以 `\0` 拼接后的 deflate 压缩数据。
const ZH_HANT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/zh-Hant.ftl.deflate"));
/// 英文各 `.ftl` 以 `\0` 拼接后的 deflate 压缩数据。
const EN_US: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/en-US.ftl.deflate"));

/// 英文语言包中所有消息标识按行拼接的静态文本：各处 `t!` 宏引用的消息标识都指向这份文本中的
/// 切片，避免程序另存重复的标识字符串。
const EN_US_IDS: &str = {
    const SOURCE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/en-US.ids"));
    static TEXT: [u8; SOURCE.len()] = *SOURCE.first_chunk().unwrap();
    match std::str::from_utf8(&TEXT) {
        Ok(text) => text,
        Err(_) => panic!("en-US.ids 不是有效的 UTF-8 文本"),
    }
};

/// 返回 `locale` 的各文件名及其解压后的内容。
///
/// 仅在首次构造该语言的 `FluentBundle` 时调用一次，不保留压缩前的整份副本。
pub(crate) fn sources(locale: Locale) -> impl Iterator<Item = (&'static str, String)> {
    let compressed = match locale {
        Locale::ZhCn => ZH_CN,
        Locale::ZhHant => ZH_HANT,
        Locale::EnUs => EN_US,
    };
    let bytes = miniz_oxide::inflate::decompress_to_vec(compressed)
        .expect("embedded locale catalog must decompress");
    let joined = String::from_utf8(bytes).expect("embedded locale catalog must be UTF-8");
    let parts: Vec<String> = joined.split('\0').map(str::to_owned).collect();
    assert_eq!(
        parts.len(),
        FILES.len(),
        "embedded locale catalog file count mismatch"
    );
    FILES.iter().copied().zip(parts)
}

/// 标识索引的槽位数，须大于消息总数，使查找总能遇到空槽位。
const CAPACITY: usize = 8192;

/// 返回标识 `id` 在索引中的起始槽位。
const fn bucket(id: &[u8]) -> usize {
    let len = id.len();
    let mut hash = 0;
    let mut i = 0;
    while i < len {
        hash = (hash * 31 + id[i] as usize) % CAPACITY;
        i += 1;
    }
    hash
}

/// 英文语言包中各消息的标识，按 [`bucket`] 散列，冲突时顺延到下一个槽位。
///
/// 仅在编译时使用。元素是 [`EN_US_IDS`] 的切片，空字符串表示空槽位。
static IDS: [&str; CAPACITY] = {
    let mut ids = [""; CAPACITY];
    let mut count = 0;
    let bytes = EN_US_IDS.as_bytes();
    let len = bytes.len();
    let mut at = 0;
    while at < len {
        let start = at;
        while at < len && bytes[at] != b'\n' {
            at += 1;
        }
        if at > start {
            let id = EN_US_IDS.split_at(start).1.split_at(at - start).0;
            let mut slot = bucket(id.as_bytes());
            while !ids[slot].is_empty() {
                slot = (slot + 1) % CAPACITY;
            }
            ids[slot] = id;
            count += 1;
            assert!(count < CAPACITY, "消息标识的索引已满");
        }
        at += 1;
    }
    ids
};

/// 返回英文语言包原文中与 `id` 相同的切片，使程序不必另存一份标识。未收录时返回 `id` 本身。
///
/// 供 [`t!`](crate::t) 在编译时调用。循环内不调用函数，以减少编译时求值的开销。
#[doc(hidden)]
pub const fn message_id(id: &'static str) -> &'static str {
    let bytes = id.as_bytes();
    let len = bytes.len();
    let mut slot = bucket(bytes);
    loop {
        let found = IDS[slot];
        let other = found.as_bytes();
        if other.is_empty() {
            return id;
        }
        if other.len() == len {
            let mut i = 0;
            while i < len && other[i] == bytes[i] {
                i += 1;
            }
            if i == len {
                return found;
            }
        }
        slot = (slot + 1) % CAPACITY;
    }
}
