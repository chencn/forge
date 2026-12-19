//! `touch` 的测试：点按、长按、滚动、多指取消与直接拖动的手势识别，不依赖窗口和真实时钟。

use super::*;

fn event(id: u64, phase: TouchPhase) -> Touch {
    Touch {
        device_id: DeviceId::dummy(),
        phase,
        location: PhysicalPosition::new(0.0, 0.0),
        force: None,
        id,
    }
}

#[test]
fn cancelled_contacts_and_late_events_do_not_click() {
    let mut state = TouchState::default();
    let now = Instant::now();
    state.update(&event(1, TouchPhase::Started), (0.0, 0.0), now, false);
    assert_eq!(
        state.update(&event(1, TouchPhase::Cancelled), (0.0, 0.0), now, false),
        None
    );
    assert_eq!(
        state.update(&event(1, TouchPhase::Ended), (0.0, 0.0), now, false),
        None
    );
    assert_eq!(
        state.update(&event(2, TouchPhase::Moved), (0.0, 0.0), now, false),
        None
    );
    assert_eq!(state.hold(now + LONG_PRESS), None);
    assert!(!state.active());
}

#[test]
fn direct_drags_release_and_cancel_without_turning_into_taps() {
    let mut state = TouchState::default();
    let now = Instant::now();
    assert_eq!(
        state.update(&event(1, TouchPhase::Started), (10.0, 20.0), now, true),
        Some(Action::Press((10.0, 20.0)))
    );
    assert_eq!(state.deadline(), None);
    assert_eq!(
        state.update(&event(1, TouchPhase::Moved), (10.0, 25.0), now, false),
        Some(Action::Move((10.0, 25.0)))
    );
    assert_eq!(
        state.update(&event(1, TouchPhase::Ended), (10.0, 30.0), now, false),
        Some(Action::Release((10.0, 30.0)))
    );
    state.update(&event(2, TouchPhase::Started), (10.0, 20.0), now, true);
    assert_eq!(
        state.update(&event(3, TouchPhase::Started), (20.0, 20.0), now, true),
        Some(Action::CancelDrag)
    );
    assert_eq!(
        state.update(&event(2, TouchPhase::Ended), (10.0, 20.0), now, false),
        None
    );
}
