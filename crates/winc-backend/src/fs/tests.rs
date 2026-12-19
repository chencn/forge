//! 文件操作：本机路径的结果与 `std::fs` 一致，虚拟路径被拒绝。

use super::*;
use crate::{Target, virtual_path};

#[test]
fn virtual_paths_need_a_connection_and_never_touch_the_local_file_system() {
    let file = virtual_path(&Target::new("unconnected-fs").unwrap(), b"/etc/hosts");
    let unconnected = |result: io::Result<()>| {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
    };
    unconnected(metadata(&file).map(drop));
    unconnected(symlink_metadata(&file).map(drop));
    unconnected(read(&file).map(drop));
    unconnected(read_to_string(&file).map(drop));
    unconnected(read_link(&file).map(drop));
    // 取不到信息时各项判断为否：无法确定不等于存在。
    assert!(!exists(&file) && !is_file(&file) && !is_dir(&file) && !is_symlink(&file));
    for result in metadata_many(&[&file]) {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
    }
}
