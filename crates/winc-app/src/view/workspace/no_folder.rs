//! 未打开目录时搜索页的空状态。

use super::*;

/// 绘制「打开目录后可在文件中查找」和下面的「打开目录」主按钮，返回按钮的位置；放不下按钮时
/// 返回 `None`。
pub(super) fn draw_open_folder(
    app: &App,
    frame: &mut Frame<'_>,
    (area, span): (Rect, Rect),
    hovered: bool,
) -> Option<Rect> {
    let top = draw_empty_state(
        app,
        frame,
        (area, span),
        t!("workspace-search-no-folder"),
        None,
    );
    let label = t!("editor-welcome-open-folder");
    let rect = empty_action_rect(app, frame, area, top, label)?;
    draw_action_button(app, frame, rect, label, ButtonRole::Primary, true, hovered);
    Some(rect)
}
