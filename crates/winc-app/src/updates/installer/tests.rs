//! `installer` 的测试：区分安装版与便携版的标记，校验通过的安装包保留到退出时使用。

use ed25519_dalek::{Signer, SigningKey};

use super::super::tests::{file_url, has_curl};
use super::*;

/// 验证通过后安装包留在目录中，签名不对时删除整个目录。
///
/// 没有 `curl` 时（下载命令不可用）跳过这个测试。
#[test]
fn a_verified_installer_is_kept_for_exit() {
    if !has_curl() {
        return;
    }
    let root = std::env::temp_dir().join(format!("winc-installer-{}", std::process::id()));
    let dir = root.join("update");
    std::fs::create_dir_all(&root).unwrap();
    let served = root.join("served.exe");
    let bytes = b"new installer".to_vec();
    std::fs::write(&served, &bytes).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let item = Item {
        version: "9.9.9".into(),
        url: file_url(&served),
        length: bytes.len() as u64,
        signature: key.sign(&bytes).to_bytes(),
    };

    let other = SigningKey::from_bytes(&[9; 32]).verifying_key();
    assert!(prepare_in(&dir, &item, &other, Kind::Nsis, &|_| {}).is_err());
    assert!(!dir.exists());

    let setup = prepare_in(&dir, &item, &key.verifying_key(), Kind::Nsis, &|_| {}).unwrap();
    assert_eq!(std::fs::read(&setup).unwrap(), bytes);
    assert_eq!(setup.extension().unwrap(), "exe");
    let setup = prepare_in(&dir, &item, &key.verifying_key(), Kind::Msi, &|_| {}).unwrap();
    assert_eq!(setup.extension().unwrap(), "msi");
    assert_eq!(std::fs::read(&setup).unwrap(), bytes);
    // 核对过的内容的摘要记了下来，安装前由更新进程再比对。
    let verified = VERIFIED.lock().unwrap().clone();
    let sha256 = "8c2c3f289557cbc430c7b0b40c01a0a0b535fa68c1abdff3cecf6d2d8eb5a7d2";
    assert_eq!(verified, Some((setup, sha256.to_owned())));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn last_install_error_is_read_once_and_cleared() {
    let dir = std::env::temp_dir().join(format!("winc-installer-err-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("install-error.log");
    std::fs::write(
        &log,
        "\u{feff}installer failed with 1603\r\nstack trace\r\n",
    )
    .unwrap();

    assert_eq!(
        take_last_error_in(&dir).as_deref(),
        Some("installer failed with 1603")
    );
    assert!(!log.exists());
    assert_eq!(take_last_error_in(&dir), None);
    let _ = std::fs::remove_dir_all(&dir);
}
