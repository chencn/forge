//! `placement` 的测试：显示器变化以后窗口的大小和位置，以及新窗口的层叠位置。

use super::*;

const MAIN: Screen = Screen {
    x: 0.0,
    y: 0.0,
    width: 3840.0,
    height: 2160.0,
    scale: 2.0,
    work: None,
};

const LEFT: Screen = Screen {
    x: -1920.0,
    y: 0.0,
    width: 1920.0,
    height: 1080.0,
    scale: 1.0,
    work: None,
};

fn frame(position: Option<(f64, f64)>, width: f64, height: f64, scale: f64) -> WindowFrame {
    WindowFrame {
        position,
        width,
        height,
        scale,
        maximized: false,
    }
}

/// 回归 #95：从已最小化的窗口打开新窗口时，Windows 报告的位置为 (-32000, -32000)，错开后的位置
/// 不在任何显示器上，校验时不予采用，由系统决定。
#[test]
fn a_window_cascaded_from_a_minimized_one_is_not_placed_off_screen() {
    let at = cascaded((-32000.0, -32000.0), 2.0);
    assert_eq!(at, (-31944.0, -31944.0));
    let placed = place(&frame(Some(at), 1280.0, 820.0, 2.0), &[MAIN, LEFT]);
    assert_eq!(placed.position, None);
    assert_eq!((placed.width, placed.height), (1280.0, 820.0));
}

/// 回归 #1769：独立设置窗口优先恢复上次记录的位置，没有记录或上次所在的显示器已断开时在
/// 来源编辑窗口所在的显示器上居中显示，不总是跳回主屏。
#[test]
fn settings_window_remembers_position_and_centers_on_parent_monitor() {
    let default = (880.0, 620.0);
    let min = (660.0, 480.0);
    // 副屏（LEFT）上的编辑窗口打开设置，尚无记录时居中于副屏。
    let parent_left = super::super::WindowBounds {
        position: (-1800.0, 100.0),
        size: (1400.0, 860.0),
        scale: 1.0,
    };
    let (_, placed) = place_settings(None, Some(parent_left), default, min, &[MAIN, LEFT]);
    let (x, y) = placed.position.unwrap();
    assert_eq!((placed.width, placed.height), default);
    assert!(
        x >= LEFT.x && x + placed.width <= LEFT.x + LEFT.width,
        "x={x}"
    );
    assert!(
        y >= LEFT.y && y + placed.height <= LEFT.y + LEFT.height,
        "y={y}"
    );

    // 记下副屏上的位置与大小后，再次打开沿用该位置和大小。
    let saved = frame(Some((-1700.0, 140.0)), 960.0, 680.0, 1.0);
    let (_, placed) = place_settings(Some(saved), None, default, min, &[MAIN, LEFT]);
    assert_eq!(placed.position, Some((-1700.0, 140.0)));
    assert_eq!((placed.width, placed.height), (960.0, 680.0));

    // 副屏拔掉后，回退到居中于主屏上的来源窗口。
    let parent_main = super::super::WindowBounds {
        position: (400.0, 200.0),
        size: (2000.0, 1400.0),
        scale: 2.0,
    };
    let (_, placed) = place_settings(Some(saved), Some(parent_main), default, min, &[MAIN]);
    let (x, y) = placed.position.unwrap();
    assert_eq!((placed.width, placed.height), default);
    assert!(
        x >= MAIN.x && x + placed.width * MAIN.scale <= MAIN.width,
        "x={x}"
    );
    assert!(
        y >= MAIN.y && y + placed.height * MAIN.scale <= MAIN.height,
        "y={y}"
    );
}

#[cfg(windows)]
#[test]
#[ignore = "creates a temporary window; requires an interactive Windows desktop"]
fn maximizing_immediately_after_a_move_keeps_the_new_normal_frame() {
    use std::sync::Arc;

    use winit::application::ApplicationHandler;
    use winit::event::WindowEvent;
    use winit::event_loop::EventLoop;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::window::{Window, WindowId};

    struct TestApp(bool);
    impl ApplicationHandler for TestApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let window = Arc::new(
                event_loop
                    .create_window(
                        Window::default_attributes()
                            .with_decorations(false)
                            .with_visible(false)
                            .with_inner_size(winit::dpi::LogicalSize::new(720.0, 480.0)),
                    )
                    .unwrap(),
            );
            let mut app = App::for_test(Default::default(), Default::default());
            app.window.handle = Some(Arc::clone(&window));
            assert!(crate::windows::show_cloaked(&window, false));
            app.note_window_frame();
            let before = app.window.frame.unwrap();
            let (x, y) = before.position.unwrap();
            window.set_outer_position(PhysicalPosition::new(x + 40.0, y + 30.0));
            let pos = window.outer_position().unwrap();
            let moved = (f64::from(pos.x), f64::from(pos.y));
            assert_ne!(moved, (x, y));

            app.window_frame_changed();
            window.set_maximized(true);
            let saved = app.window_frame_now().unwrap();
            assert!(saved.maximized);
            assert_eq!(saved.position, Some(moved));

            self.0 = true;
            event_loop.exit();
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    let event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut app = TestApp(false);
    event_loop.run_app(&mut app).unwrap();
    assert!(app.0);
}
