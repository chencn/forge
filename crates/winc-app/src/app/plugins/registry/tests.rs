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
