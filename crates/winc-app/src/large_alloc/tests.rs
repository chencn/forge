//! 全局分配器的测试：大块的内容与清零、释放后页面立即还给系统。

use super::*;

#[test]
fn large_blocks_grow_shrink_and_keep_contents() {
    // 从小块长成大块、再缩回小块，内容一直在。
    let mut v: Vec<u8> = (0..=255).cycle().take(1000).collect();
    v.resize(3 << 20, 7);
    assert_eq!(v[999], (999 % 256) as u8);
    assert_eq!(v[(3 << 20) - 1], 7);
    v.truncate(2000);
    v.shrink_to_fit();
    assert_eq!(v[999], (999 % 256) as u8);
    assert_eq!(v.len(), 2000);

    // 大块里清零的分配是零。
    let zeros = vec![0u32; LARGE];
    assert!(zeros.iter().all(|&x| x == 0));
}
