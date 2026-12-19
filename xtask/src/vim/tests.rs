//! 录制工具的测试：脚本的生成与结果的解析不需要 `vim`；实际录制的核对标记为 `#[ignore]`。

use super::*;

/// 用本机的 `vim` 重新录制全部用例，核对与现有的录制文件一致。
///
/// 需要 `/usr/bin/vim` 为 9.1：`cargo test -p xtask recordings -- --ignored`。
#[test]
#[ignore = "需要本机安装 vim 9.1"]
fn recordings_are_up_to_date() {
    assert_eq!(fixtures(&["--check".to_owned()]), Ok(true));
}
