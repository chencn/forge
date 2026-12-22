//! 本机基础操作的测试：临时文件名的长度，目标被打开时的替换，以及关闭后删除的临时文件。

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("winc-backend-local-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 回归（Windows）：大文件文档一直开着原文件、文件系统不支持 POSIX 式的替换时，保存曾报拒绝访问。
///
/// 先移开旧文件再换上新文件：换完以后没有留下移开的文件；新文件换不上时旧文件回到原处。
#[test]
fn files_held_open_are_replaced_by_moving_them_aside() {
    let dir = scratch("aside");
    let path = dir.join("big.txt");
    std::fs::write(&path, "old").unwrap();
    let held = std::fs::File::open(&path).unwrap();
    let temp = dir.join("big.txt.tmp");
    std::fs::write(&temp, "new").unwrap();
    replace_aside(&temp, &path).unwrap();
    drop(held);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "移开的旧文件已删掉"
    );

    let missing = dir.join("missing.tmp");
    assert!(replace_aside(&missing, &path).is_err());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "new",
        "旧文件回到原处"
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
/// 回归（macOS）：SMB、`WebDAV` 等网络卷不支持 `F_FULLFSYNC`，`sync_all` 会以 `ENOTSUP`、
/// `ENOTTY` 或 `EINVAL` 失败，保存曾因此报错。
///
/// 这些错误改用 `fsync`（`fsync` 失败时仍向上返回）；其他错误（如 `EIO`）直接返回，不再尝试 `fsync`。
#[cfg(target_vendor = "apple")]
#[test]
fn volumes_without_full_sync_fall_back_to_fsync() {
    use std::io::Error;
    let failed = || Err(Error::from_raw_os_error(libc::EIO));

    for code in [libc::ENOTSUP, libc::ENOTTY, libc::EINVAL] {
        let unsupported = || Err(Error::from_raw_os_error(code));
        assert!(sync_fallback(unsupported(), || Ok(())).is_ok(), "{code}");
        let error = sync_fallback(unsupported(), failed).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EIO), "{code}");
    }
    let error = sync_fallback(failed(), || panic!("不应改用 fsync")).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EIO));
}

#[test]
fn decode_console_output_keeps_valid_utf8_borrowed() {
    let text = "error: 未找到 node\n";
    let decoded = decode_console_output(text.as_bytes());
    assert!(matches!(decoded, std::borrow::Cow::Borrowed(_)));
    assert_eq!(decoded, text);

    #[cfg(windows)]
    {
        // CP936 (GBK) bytes for "不是内部或外部命令"
        let gbk = b"\xb2\xbb\xca\xc7\xc4\xda\xb2\xbf\xbb\xf2\xcd\xe2\xb2\xbf\xc3\xfc\xc1\xee";
        assert_eq!(
            decode_windows_codepage(gbk, 936).as_deref(),
            Some("不是内部或外部命令")
        );
    }
}
