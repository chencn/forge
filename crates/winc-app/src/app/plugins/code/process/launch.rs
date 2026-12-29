//! 代码插件进程的在途启动登记与等待（用于退出及更新/卸载前回收句柄）。

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Instant;

use crate::winc::WindowKey;

/// 仅登记已进入创建阶段且尚未移交或释放句柄的启动任务。
pub(super) struct Launching {
    pub(super) window: Option<WindowKey>,
    pub(super) plugin: String,
    pub(super) generation: u64,
}

static LAUNCHES: Mutex<Vec<Launching>> = Mutex::new(Vec::new());
static RELEASED: Condvar = Condvar::new();

impl Launching {
    /// 仅后台线程等待同一窗口、同一插件的上一次启动结束。
    pub(super) fn enter(self) -> impl Drop {
        struct Guard(Option<WindowKey>, u64);
        impl Drop for Guard {
            fn drop(&mut self) {
                let mut active = LAUNCHES.lock().unwrap_or_else(PoisonError::into_inner);
                active.retain(|run| (run.window, run.generation) != (self.0, self.1));
                RELEASED.notify_all();
            }
        }
        let active = LAUNCHES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut active = RELEASED
            .wait_while(active, |runs| {
                runs.iter()
                    .any(|run| run.window == self.window && run.plugin == self.plugin)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let guard = Guard(self.window, self.generation);
        active.push(self);
        guard
    }
}

/// 所有窗口撤销启动请求后，检查已通过取消检查的启动任务是否已释放句柄。
pub(crate) fn launching_plugins() -> bool {
    !LAUNCHES.try_lock().is_ok_and(|active| active.is_empty())
}

/// 等待插件 `plugin` 所有窗口的在途启动释放目录与进程句柄（至多等到 `deadline`）。
pub(crate) fn wait_plugin_launches(plugin: &str, deadline: Instant) {
    let mut active = LAUNCHES.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if !active.iter().any(|run| run.plugin == plugin) {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let (next, timeout) = RELEASED
            .wait_timeout(active, left)
            .unwrap_or_else(PoisonError::into_inner);
        active = next;
        if timeout.timed_out() {
            break;
        }
    }
}
