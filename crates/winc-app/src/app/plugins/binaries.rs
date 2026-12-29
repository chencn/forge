//! 插件声明的预编译程序：安装前的提示、下载与校验。

use sha2::{Digest, Sha256};
use winc_config::plugin::{Arch, Binary, MainProcess, Platform};

use super::*;

/// 下载预编译程序的最长等待时间，单位为秒。
const DOWNLOAD_TIMEOUT: u64 = 600;

/// 插件中存放下载的程序的顶层目录。
pub(super) const BIN_DIR: &str = ".winc-bin";

/// 目录 [`BIN_DIR`] 中记录压缩包 SHA-256 的文件。
pub(super) const DIGEST_FILE: &str = ".sha256";

/// 返回内容 `bytes` 的 SHA-256，小写十六进制。
pub(super) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 返回插件为本机声明的预编译程序，没有声明时为 `None`。
pub(super) fn selected(plugin: &Plugin) -> Option<&Binary> {
    plugin.main.as_ref().and_then(MainProcess::binary)
}

/// 返回插件为本机声明的预编译程序。插件声明了预编译程序却没有适用于本机的一项时失败。
pub(super) fn for_machine(plugin: &Plugin) -> Result<Option<Binary>, String> {
    let declared = plugin
        .main
        .as_ref()
        .is_some_and(|main| !main.binaries.is_empty());
    match selected(plugin) {
        Some(binary) => Ok(Some(binary.clone())),
        None if declared => {
            let arch = Arch::local().map_or(std::env::consts::ARCH, Arch::key);
            Err(t!(
                "settings-plugin-binary-missing",
                name = plugin.name.as_str(),
                system = format!("{} {arch}", Platform::LOCAL.name())
            ))
        }
        None => Ok(None),
    }
}

/// 使用 `curl`（仅限 HTTPS，不回退到 `wget`）下载 `binary` 并核对字节数和 SHA-256，`name` 是插件名称。
pub(super) fn download(name: &str, binary: &Binary) -> Result<Vec<u8>, String> {
    let bytes = crate::web::fetch_https(&binary.url, DOWNLOAD_TIMEOUT, Some(binary.size)).map_err(
        |failure| {
            t!(
                "settings-plugin-binary-failed",
                name = name,
                reason = failure.message()
            )
        },
    )?;
    verify(name, binary, &bytes)?;
    Ok(bytes)
}

/// 核对内容 `bytes` 的字节数和 SHA-256 与清单声明的相同。
fn verify(name: &str, binary: &Binary, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != binary.size || sha256(bytes) != binary.sha256 {
        return Err(t!("settings-plugin-binary-mismatch", name = name));
    }
    Ok(())
}

/// 返回下载地址的主机，不含用户信息。
fn host(url: &str) -> &str {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    rest[..end].rsplit('@').next().unwrap_or_default()
}

/// 返回安装前提示下载的一行说明。
pub(super) fn download_line(binary: &Binary) -> String {
    t!(
        "settings-plugin-binary-download",
        size = winc_editor::size_text(binary.size),
        host = host(&binary.url)
    )
}

/// 已安装的插件目录 `folder` 中记录的程序压缩包 SHA-256，没有记录时为 `None`。
pub(super) fn installed_digest(folder: &Path) -> Option<String> {
    let text = fs::read_to_string(folder.join(BIN_DIR).join(DIGEST_FILE)).ok()?;
    Some(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_must_match_the_declared_size_and_digest() {
        let bytes = b"archive";
        let binary = |size: u64, sha256: String| Binary {
            url: "https://example.com/a.zip".to_owned(),
            sha256,
            size,
        };
        let digest = sha256(bytes);
        assert!(verify("p", &binary(7, digest.clone()), bytes).is_ok());
        assert!(verify("p", &binary(8, digest.clone()), bytes).is_err());
        assert!(verify("p", &binary(7, sha256(b"other")), bytes).is_err());
        assert!(verify("p", &binary(7, digest), b"archivf").is_err());
        assert_eq!(
            host("https://user:pw@example.com:8443/a?b#c"),
            "example.com:8443"
        );
        assert_eq!(host("https://example.com?x=@y"), "example.com");
    }
}
