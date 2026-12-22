//! `programs` 的测试：清单、下载地址、缓存的清理和取出的程序的核对。

use super::*;

/// 安装位置或缓存中的程序要与清单相符才用：字节数和 SHA-256 都核对。
#[test]
fn a_program_is_used_only_when_it_matches_the_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("winc-server-Linux-x86_64");
    std::fs::write(&path, b"server").unwrap();
    let listed = Listed {
        system: "Linux-x86_64".to_owned(),
        size: 6,
        sha256: sha256(b"server"),
    };
    assert_eq!(read(&path, &listed).as_deref(), Some(&b"server"[..]));
    std::fs::write(&path, b"sErver").unwrap();
    assert_eq!(read(&path, &listed), None);
}

/// 手动导入任意文件名的下载文件时，校验大小与 SHA-256，匹配则写入缓存目录，不匹配则拒绝。
#[test]
fn manual_import_verifies_checksum_and_stores_in_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let listed = Listed {
        system: "Linux-x86_64".to_owned(),
        size: 11,
        sha256: sha256(b"winc-binary"),
    };

    // 错误文件被拒绝。
    let wrong = dir.path().join("downloaded-wrong");
    std::fs::write(&wrong, b"wrong-bytes").unwrap();
    assert!(import_listed(&listed, &wrong, Some(&cache)).is_err());

    // 任意文件名的正确文件通过校验并写入 `<cache>/<digest>/winc-server-Linux-x86_64`。
    let good = dir.path().join("winc-server-9.9.9-Linux-x86_64");
    std::fs::write(&good, b"winc-binary").unwrap();
    let stored = import_listed(&listed, &good, Some(&cache)).unwrap();
    assert_eq!(
        stored,
        cache.join(listed.digest()).join("winc-server-Linux-x86_64")
    );
    assert_eq!(read(&stored, &listed).as_deref(), Some(&b"winc-binary"[..]));
}
