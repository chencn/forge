//! 输入的测试：浮层的焦点和快捷键、右键菜单、输入法接管的按键。

use super::*;

pub(super) mod menus;

#[test]
fn losing_focus_cancels_a_pressed_confirmation_button() {
    let mut app = blank_app(false);
    app.show_confirm("删除文件", "", "删除", |_| None);
    paint(&mut app);
    let button = app.overlays.alert.as_ref().unwrap().parts.buttons[0];
    let point = (button.x + 4.0, button.y + 4.0);
    app.on_mouse_move(point.0, point.1);
    app.on_mouse_down(MouseButton::Left);
    app.focus_changed(false);
    app.focus_changed(true);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.overlays.alert.is_some());
    click(&mut app, point);
    assert!(app.overlays.alert.is_none());
}

#[test]
fn status_bar_and_popup_items_activate_on_release() {
    let mut app = blank_app(false);
    app.new_file();
    paint(&mut app);

    let rect = app
        .hits
        .status
        .iter()
        .find_map(|&(r, item)| (item == StatusItem::Language).then_some(r))
        .expect("language status item should be painted");
    let point = (rect.x + 4.0, rect.y + 4.0);

    // 按下后拖开松手不应弹出菜单。
    app.on_mouse_move(point.0, point.1);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.popup().is_none());
    app.on_mouse_move(point.0, rect.y - 40.0);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.popup().is_none());

    // 在同一项上按下并松开才弹出菜单。
    app.on_mouse_move(point.0, point.1);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.popup().is_none());
    app.on_mouse_up(MouseButton::Left);
    assert!(app.popup().is_some());
    paint(&mut app);

    // 菜单项按下不立即执行，移开松开取消；在同一项上松开才执行并关闭菜单。
    let row_rect = app.popup().unwrap().levels[0]
        .row_rects
        .iter()
        .zip(&app.popup().unwrap().levels[0].rows)
        .find_map(|(&r, row)| matches!(row, PopupRow::Item { enabled: true, .. }).then_some(r))
        .expect("enabled language item");
    let item_pt = (row_rect.x + 8.0, row_rect.y + 4.0);
    app.on_mouse_move(item_pt.0, item_pt.1);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.popup().is_some());
    app.on_mouse_move(0.0, 0.0);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.popup().is_some());

    app.on_mouse_move(item_pt.0, item_pt.1);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.popup().is_some());
    app.on_mouse_up(MouseButton::Left);
    assert!(app.popup().is_none());
}
