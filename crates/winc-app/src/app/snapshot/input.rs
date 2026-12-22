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
