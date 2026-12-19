//! 十六进制视图的测试：从二进制文件的占位页进入，点选、拖选、键盘移动、复制、转到偏移，文件
//! 变化后重新读取，以及从编码菜单切回文本。

use super::*;

/// 有未保存修改的文档切到十六进制之前要确认：没有窗口（测试中）时只在状态栏说明，修改留着。
#[test]
fn a_dirty_document_is_not_switched_to_hex_silently() {
    let dir = sample_folder("hex-dirty");
    let mut app = app_with(&dir.join("short.rs"), false);
    app.run(winc_editor::Command::Insert("x".into()));
    app.show_hex();
    let doc = app.editor.active().unwrap();
    assert!(doc.hex.is_none() && doc.is_dirty());
    assert_eq!(
        app.status.message.as_deref(),
        Some(winc_i18n::t!("workspace-reopen-dirty"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}
