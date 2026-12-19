//! 十六进制视图的测试：跨块读取、文件变化后重新打开、选区与复制的写法。

use super::*;
use crate::test_util::scratch;

#[test]
fn bytes_are_read_across_blocks_and_files_reload() {
    let dir = scratch("hex-read");
    let path = dir.join("data.bin");
    let data: Vec<u8> = (0..BLOCK * 2 + 10).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let mut view = HexView::open(&path);
    assert_eq!(view.size(), data.len() as u64);
    assert_eq!(view.rows(), data.len().div_ceil(ROW as usize));
    let from = BLOCK - 3;
    assert_eq!(view.bytes(from, 8), data[from as usize..from as usize + 8]);
    // 读到文件末尾为止。
    let tail = data.len() as u64 - 4;
    assert_eq!(view.bytes(tail, 100), data[tail as usize..]);
    assert!(view.bytes(data.len() as u64, 4).is_empty());

    view.move_to(tail + 2, false);
    std::fs::write(&path, b"MZ\x90\x00").unwrap();
    let metadata = winc_backend::fs::metadata(&path).unwrap();
    assert!(view.outdated(&metadata));
    view.refresh(&metadata);
    assert_eq!((view.size(), view.rows()), (4, 1));
    assert_eq!(view.bytes(0, 16), b"MZ\x90\x00");
    assert_eq!(view.selection(), 3..4);
    std::fs::remove_dir_all(&dir).unwrap();
}
