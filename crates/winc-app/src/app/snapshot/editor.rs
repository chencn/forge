//! 编辑区的测试：编辑、多光标、折叠、格式化、导航、粘贴、滚动与缩略图、十六进制视图、
//! 需要整形的文字。

use super::*;

mod compare;
pub(super) mod cursors;
pub(super) mod editing;
mod hex;
mod snippet;
mod text_drag;
// 格式化的测试用 sh 脚本冒充格式化工具。
#[cfg(unix)]
pub(super) mod format;
pub(super) mod navigation;
pub(super) mod paste;
mod vim;

/// 当前编辑文档的全文。
fn text(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    doc.text_range(0, doc.text().end_pos()).unwrap()
}
