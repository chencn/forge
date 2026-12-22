//! 应用内更新的测试：latest.json 的读取、版本比较，以及下载、核对和替换（用 `file://`
//! 地址，不连网）。

use ed25519_dalek::{Signer, SigningKey};

use super::*;

/// 测试用的签名密钥。
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// `path` 的 `file://` 地址：Windows 上为 `file:///C:/…`。
pub(super) fn file_url(path: &Path) -> String {
    let path = path.display().to_string().replace('\\', "/");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

/// 有没有 `curl`：下载类的测试要用它，没有时跳过这些测试。
#[cfg(windows)]
pub(super) fn has_curl() -> bool {
    crate::web::command("curl")
        .arg("--version")
        .output()
        .is_ok()
}

/// 下载签名正确的文件替换原来的 AppImage，保留可执行；签名或大小不对时原文件不动，也不留下
/// 下载到一半的文件。
#[cfg(unix)]
#[test]
fn a_verified_download_replaces_the_appimage() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("winc-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let appimage = dir.join("winc.AppImage");
    std::fs::write(&appimage, b"old version").unwrap();
    std::fs::set_permissions(&appimage, std::fs::Permissions::from_mode(0o700)).unwrap();
    let new = dir.join("served.bin");
    let bytes = b"new version, a bit longer".to_vec();
    std::fs::write(&new, &bytes).unwrap();
    let key = signing_key();
    let item = Item {
        version: "9.9.9".into(),
        url: file_url(&new),
        length: bytes.len() as u64,
        signature: key.sign(&bytes).to_bytes(),
        tauri_signature: None,
    };
    let leftovers = || {
        std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".update")
            })
            .count()
    };

    // 别的密钥签的、长度不对的：报错，原文件不动。
    let other = SigningKey::from_bytes(&[9; 32]).verifying_key();
    let error = appimage::prepare(&item, &appimage, &other, &|_| {}).unwrap_err();
    assert!(error.contains("签名"), "{error}");
    let long = Item {
        length: 999,
        ..item.clone()
    };
    assert!(appimage::prepare(&long, &appimage, &key.verifying_key(), &|_| {}).is_err());
    let missing = Item {
        url: file_url(&dir.join("missing")),
        ..item.clone()
    };
    assert!(appimage::prepare(&missing, &appimage, &key.verifying_key(), &|_| {}).is_err());
    assert_eq!(std::fs::read(&appimage).unwrap(), b"old version");
    assert_eq!(leftovers(), 0);

    // 下载期间报告的百分比不超过 100，也不倒退。
    let reported = std::cell::RefCell::new(Vec::new());
    let progress = |percent: u8| reported.borrow_mut().push(percent);
    let program = appimage::prepare(&item, &appimage, &key.verifying_key(), &progress).unwrap();
    let reported = reported.into_inner();
    assert!(reported.windows(2).all(|w| w[0] <= w[1]), "{reported:?}");
    assert!(reported.iter().all(|&p| p <= 100), "{reported:?}");
    assert_eq!(program, appimage);
    assert_eq!(std::fs::read(&appimage).unwrap(), bytes);
    let mode = std::fs::metadata(&appimage).unwrap().permissions().mode();
    assert_eq!(mode & 0o755, 0o755, "{mode:o}");
    assert_eq!(leftovers(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn forge_latest_json_picks_this_platform() {
    let json = r#"{
      "version": "2.1.0",
      "notes": "test",
      "platforms": {
        "windows-x86_64": { "signature": "old", "url": "https://github.com/chencn/forge/releases/download/v2.1.0/Forge_x64-setup.exe" },
        "windows-x86_64-nsis": { "signature": "sig", "url": "https://github.com/chencn/forge/releases/download/v2.1.0/Forge_2.1.0_x64-setup.exe" },
        "linux-x86_64": { "signature": "linux", "url": "https://github.com/chencn/forge/releases/download/v2.1.0/Forge_amd64.AppImage" },
        "darwin-aarch64": { "signature": "mac-arm", "url": "https://github.com/chencn/forge/releases/download/v2.1.0/Forge_arm64.app.tar.gz" },
        "darwin-x86_64": { "signature": "mac-x64", "url": "https://github.com/chencn/forge/releases/download/v2.1.0/Forge_x64.app.tar.gz" }
      }
    }"#;
    let item = forge_item(json, "https://gh-proxy.com/").unwrap();
    assert_eq!(item.version, "2.1.0");
    // 按本平台取对应条目：Windows 取 NSIS，Linux 取 AppImage，macOS 取 darwin 条目。
    let (signature, file) = if cfg!(windows) {
        ("sig", "Forge_2.1.0_x64-setup.exe")
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            ("mac-arm", "Forge_arm64.app.tar.gz")
        } else {
            ("mac-x64", "Forge_x64.app.tar.gz")
        }
    } else {
        ("linux", "Forge_amd64.AppImage")
    };
    assert_eq!(item.tauri_signature.as_deref(), Some(signature));
    assert_eq!(
        item.url,
        format!(
            "https://gh-proxy.com/https://github.com/chencn/forge/releases/download/v2.1.0/{file}"
        )
    );
    assert_eq!(
        forge_item(json, "").unwrap().url,
        format!("https://github.com/chencn/forge/releases/download/v2.1.0/{file}")
    );
    // 非 GitHub 下载地址不接受。
    let bad = json.replace(
        &format!("https://github.com/chencn/forge/releases/download/v2.1.0/{file}"),
        "https://example.com/setup.exe",
    );
    assert!(forge_item(&bad, "").is_none());
    // 本平台条目缺失时不拿别的平台的包。
    assert!(forge_item(r#"{"version":"2.1.0","platforms":{}}"#, "").is_none());
    // 公钥固定为当前发布使用的那一把。
    assert!(forge_public_key().is_some());
}
