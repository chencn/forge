//! `winc-watch` 的测试：判断通知要做的事，以及重新扫描请求的间隔。

use super::*;

use notify::event::Flag;
use notify::{Error, Event};

#[test]
fn lost_notifications_and_errors_ask_for_a_rescan() {
    let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    assert_eq!(classify(&Ok(lost)), Outcome::Rescan);
    assert_eq!(classify(&Err(Error::generic("x"))), Outcome::Rescan);
}
