//! 打开：开头的一段、可重复的顺序读取、按偏移读取，以及文件被替换后句柄的指向。

use std::path::PathBuf;

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("winc-backend-open-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn handles_read_at_offsets_and_keep_the_file_they_opened() {
    let dir = scratch("handle");
    let file = dir.join("data.bin");
    std::fs::write(&file, "abcdefgh").unwrap();
    let handle = open(&file, 0).unwrap().into_handle();
    let copy = handle.try_clone().unwrap();

    let mut buf = [0u8; 3];
    assert_eq!(handle.read_at(2, &mut buf).unwrap(), 3);
    assert_eq!(&buf, b"cde");
    assert_eq!(copy.read_at(6, &mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"gh");
    assert_eq!(handle.read_at(8, &mut buf).unwrap(), 0);
    // 读满缓冲区，或在文件末尾提前结束。
    let mut wide = [0u8; 6];
    assert_eq!(handle.read_full(1, &mut wide).unwrap(), 6);
    assert_eq!(&wide, b"bcdefg");
    assert_eq!(handle.read_full(5, &mut wide).unwrap(), 3);
    assert_eq!(&wide[..3], b"fgh");
    assert_eq!(handle.read_full(20, &mut wide).unwrap(), 0);
    assert_eq!(handle.metadata().unwrap().len, 8);

    // 文件被改名替换：句柄仍指向打开时的内容，路径上已是新文件。
    let fresh = dir.join("fresh");
    std::fs::write(&fresh, "REPLACED-CONTENT").unwrap();
    crate::local::replace_file(&fresh, &file).unwrap();
    assert_eq!(handle.read_at(0, &mut buf).unwrap(), 3);
    assert_eq!(&buf, b"abc");
    assert_eq!(handle.metadata().unwrap().len, 8);
    assert_eq!(crate::fs::metadata(&file).unwrap().len, 16);
    drop((handle, copy));
    std::fs::remove_dir_all(&dir).unwrap();
}
