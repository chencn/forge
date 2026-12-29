//! 官方索引的身份、来源和版本约束。

use super::*;

#[test]
fn index_rejects_ambiguous_identity_and_unsafe_downloads() {
    for (old, new) in [
        ("nord.nord", "acme.zig"),
        ("acme.zig", "winc.zig"),
        ("plugins/zig", "plugins/../zig"),
        ("codeload.github.com", "invalid.example"),
        ("/zip/aaa", "/zip/bbb"),
    ] {
        assert!(
            parse_index(SAMPLE.replacen(old, new, 1).as_bytes()).is_err(),
            "{old}"
        );
    }
    // 第三方的代码插件不列出。
    let index = parse_index(SAMPLE.replacen("declarative", "code", 1).as_bytes()).unwrap();
    assert!(index.entry("acme.zig").is_none() && index.entry("nord.nord").is_some());
}

#[test]
fn same_version_migration_requires_the_original_owner_and_a_new_commit() {
    let entry = parse_index(SAMPLE.as_bytes()).unwrap().entries.remove(0);
    let mut source = winc_config::PluginSource {
        url: entry.url(),
        commit: "c".repeat(40),
        registry: Some(Box::new(RegistrySource {
            identity: Some(entry.identity),
            ..Default::default()
        })),
        path: Some("plugins/old".into()),
    };
    assert!(entry.newer_than(&entry.version, &source));
    assert!(!entry.newer_than("2.0.0", &source));
    source.registry.as_mut().unwrap().identity = Some((entry.identity.0 + 1, entry.identity.1));
    assert!(!entry.newer_than(&entry.version, &source));
    assert!(entry.newer_than("0.9.0", &source));
    source.commit = entry.commit.clone();
    assert!(!entry.newer_than("0.9.0", &source));
}

#[test]
fn fetch_prefers_primary_and_falls_back_to_github_on_failure_or_invalid_body() {
    let mut fallback_called = false;
    let index = fetch_with(
        || Ok(SAMPLE.as_bytes().to_vec()),
        || {
            fallback_called = true;
            Err(CommunityError::Offline)
        },
    )
    .unwrap();
    assert!(!fallback_called);
    assert_eq!(index.entries.len(), 2);

    // 主源不可达时回退到 GitHub 兜底。
    let index = fetch_with(|| Err(Failure::Timeout), || Ok(SAMPLE.as_bytes().to_vec())).unwrap();
    assert_eq!(index.entries.len(), 2);

    // 主源返回异常页面或非规范索引时同样回退到 GitHub 兜底。
    let index = fetch_with(
        || Ok(b"<html>502 Bad Gateway</html>".to_vec()),
        || Ok(SAMPLE.as_bytes().to_vec()),
    )
    .unwrap();
    assert_eq!(index.entries.len(), 2);

    // 主备均失败时返回备用源的错误原因。
    let err = fetch_with(|| Err(Failure::Network), || Err(CommunityError::Offline)).unwrap_err();
    assert_eq!(err, CommunityError::Offline);
}
