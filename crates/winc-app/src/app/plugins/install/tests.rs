//! 安装时只接受索引固定的完整插件目录。

use super::*;

#[test]
fn registry_installs_only_the_selected_directory_and_rejects_changed_files() {
    use winc_editor::format::Cancel;
    use winc_preview::zip::write;

    let root = tempfile::tempdir().unwrap();
    let entry = &registry::parse_index(registry::SAMPLE.as_bytes())
        .unwrap()
        .entries[0];
    let prefix = format!("winc-zig-{}/plugins", entry.commit);
    let manifest = br#"{"manifestVersion":1,"type":"declarative","license":"MIT","id":"acme.zig","name":"Zig Tools","version":"1.0.0","winc":">=0.2.0"}"#;
    let zip = |readme: &[u8]| {
        let directory = format!("{prefix}/zig/");
        write(&[
            (&directory, b"", false),
            (&format!("{prefix}/zig/plugin.json"), manifest, false),
            (&format!("{prefix}/zig/README.md"), readme, false),
            (
                &format!("{prefix}/zig/README.zh-CN.md"),
                "说明".as_bytes(),
                false,
            ),
            (&format!("{prefix}/zig/LICENSE"), b"MIT", false),
            (&format!("{prefix}/nord/plugin.json"), b"unrelated", false),
        ])
        .unwrap()
    };
    let prepare = |bytes: &[u8]| registry::prepare(entry, root.path(), bytes, &Cancel::default());
    assert!(prepare(&zip(b"changed")).is_err());
    let prepared = prepare(&zip(b"Zig")).unwrap();
    install(prepared).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("acme.zig/README.md")).unwrap(),
        "Zig"
    );
    assert!(!fs::is_file(root.path().join("acme.zig/nord/plugin.json")));
}
