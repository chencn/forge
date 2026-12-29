//! 退出流程：逐个询问各窗口、记下现场，在语言服务器完成关闭握手之前结束界面。

use std::path::PathBuf;

use winc_config::State;

use super::{Winc, WindowKey};

type Inboxes = std::collections::HashMap<WindowKey, Vec<crate::app::plugins::code::PageLimit>>;

/// ⌘Q 退出全部窗口的进度：正在问的窗口，和还没问的。
#[derive(Debug, Default)]
pub(super) struct Quitting {
    asking: Option<Asking>,
    rest: Vec<WindowKey>,
    inboxes: Option<Inboxes>,
}

/// 正在请其退出的窗口。
#[derive(Debug, Clone, Copy)]
struct Asking {
    key: WindowKey,
    /// 请求该窗口退出时它正在进行另一项询问（例如关闭标签时的保存确认），退出请求被推迟：
    /// 该询问结束后再次请求，不视为用户取消了退出。
    deferred: bool,
}

/// 运行期间上一次记入状态文件的窗口摘要，没变时跳过分配与写盘。
pub(super) struct RecordedWindows {
    folders: Vec<PathBuf>,
    mark: (Option<WindowKey>, bool, usize),
    head: bool,
    standalone: Option<winc_config::Session>,
}

impl Winc {
    /// 推进退出流程：有窗口请求退出（⌘Q，`Closing::quit_requested`）时逐个请求其他窗口退出，
    /// 由各窗口自行完成保存询问；全部窗口均已退出时返回 `true`，此时应结束事件循环。
    ///
    /// 任一窗口在询问期间选择「取消」时终止整个退出流程，已经同意退出的窗口保持打开。窗口正在
    /// 进行其他询问（关闭标签时的保存确认）时，等该询问结束后再请求它退出。
    pub(super) fn advance_quit(&mut self) -> bool {
        if self.left_screen {
            return !self.shared.lsp.borrow().running()
                && !crate::app::plugins::code::launching_plugins();
        }
        if self.quitting.is_none() {
            if !self
                .windows
                .iter()
                .any(|slot| slot.app.closing.quit_requested)
            {
                return false;
            }
            // 当前窗口最后退：下次启动打开的是它的目录（`State::last`）。从末尾往前问，当前窗口
            // 排在最前。
            let active = self.active_key();
            let mut rest: Vec<WindowKey> = (self.windows.iter())
                .filter(|slot| !slot.app.closing.quit_requested)
                .map(|slot| slot.key)
                .collect();
            rest.sort_by_key(|key| Some(*key) != active);
            self.quitting = Some(Quitting {
                rest,
                ..Default::default()
            });
        }
        loop {
            let Some(quitting) = &mut self.quitting else {
                return false;
            };
            if let Some(asking) = quitting.asking {
                let Some(app) = self.windows.iter().find(|s| s.key == asking.key) else {
                    quitting.asking = None;
                    continue;
                };
                let app = &app.app;
                if app.closing.quit_requested {
                    quitting.asking = None;
                    continue;
                }
                if app.closing_pending() {
                    return false;
                }
                if !asking.deferred {
                    self.cancel_quit();
                    return false;
                }
                // 推迟退出请求的那次询问已经结束：再次请求退出。
                self.ask_to_quit(asking.key);
                continue;
            }
            let Some(key) = quitting.rest.pop() else {
                // 其他窗口等待确认期间也可能收到修改，每轮只记录一次截止位置。
                let inboxes = quitting.inboxes.get_or_insert_with(|| {
                    self.windows
                        .iter()
                        .filter_map(|slot| {
                            let limits = slot.app.page_inbox(&crate::app::CloseRequest::Quit);
                            (!limits.is_empty()).then_some((slot.key, limits))
                        })
                        .collect()
                });
                if !inboxes.is_empty()
                    && self.windows.iter().any(|slot| {
                        inboxes
                            .get(&slot.key)
                            .is_some_and(|limits| slot.app.page_inbox_pending(limits))
                    })
                {
                    return false;
                }
                quitting.inboxes = None;
                // 询问期间新开的窗口和同意后又有修改的窗口都要确认。
                let pending = self.windows.iter_mut().find(|slot| {
                    !slot.app.closing.quit_requested
                        || slot.app.unsaved_on_quit() != slot.app.closing.approved
                });
                let Some(slot) = pending else {
                    if let Some(slot) = self.windows.first_mut() {
                        slot.app.stop_all_lsp();
                    }
                    for slot in &mut self.windows {
                        slot.app.stop_code_plugins();
                    }
                    let running = self.shared.lsp.borrow().running()
                        || crate::app::plugins::code::launching_plugins();
                    if running {
                        self.leave_screen();
                    }
                    return !running;
                };
                let key = slot.key;
                slot.app.closing.quit_requested = false;
                slot.app.closing.approved.clear();
                self.ask_to_quit(key);
                continue;
            };
            self.ask_to_quit(key);
        }
    }

    /// 在语言服务器完成关闭握手之前结束界面：记下现场，隐藏各窗口，不再接收之后启动的 `winc`。
    ///
    /// 握手可能持续数秒。现场在释放应用锁之前写完，期间启动的 `winc` 作为新的应用读取到完整的
    /// 现场。
    fn leave_screen(&mut self) {
        self.record_exit();
        self.left_screen = true;
        for slot in &self.windows {
            if let Some(window) = slot.app.system_window() {
                window.set_visible(false);
            }
        }
        self.launches = None;
    }

    /// 记下各窗口退出时的现场并写入磁盘。
    pub(super) fn record_exit(&mut self) {
        // 当前窗口最后记现场：下次启动打开的是它的目录（`State::last`）。
        let active = self.active_editor_key();
        self.windows.sort_by_key(|slot| Some(slot.key) == active);
        for slot in &mut self.windows {
            slot.app.prepare_exit();
        }
        // 各窗口提交的现场先写完：进程结束前文件里是全的，下面的写入也排在它们之后。
        winc_config::state_writer::flush();
        self.remember_windows();
    }

    /// 请窗口 `key` 退出，记为正在问的窗口。
    ///
    /// 该窗口正在进行其他询问（例如关闭标签时的保存确认）时，退出请求不会打断该询问，
    /// 记为推迟。
    fn ask_to_quit(&mut self, key: WindowKey) {
        let deferred = self.by_key(key).is_some_and(|app| {
            app.request_quit();
            !app.closing.quit_requested && app.closing_pending() && !app.quit_pending()
        });
        if let Some(quitting) = &mut self.quitting {
            quitting.asking = Some(Asking { key, deferred });
        }
    }

    /// 终止退出流程：已经同意退出的窗口保持打开，标签不关闭，备份继续写入。
    fn cancel_quit(&mut self) {
        self.quitting = None;
        // 为重新启动、完成更新而发起的退出（`relaunch::request`、`updates::restart`）被取消后，
        // 之后的退出不再重新启动，也不再启动新版本。
        crate::relaunch::cancel();
        #[cfg(not(target_os = "macos"))]
        crate::updates::cancel_restart();
        for slot in &mut self.windows {
            slot.app.closing.quit_requested = false;
            slot.app.closing.approved.clear();
        }
    }

    /// 退出时记下其他窗口开着的目录（`State::others`），下次启动时各开一个窗口；当前窗口打开了
    /// 目录时由它自己记入 `State::last`，没有打开目录时记下其中的标签（`State::standalone`）。
    ///
    /// 设置里关掉了「恢复上次的会话」时不记。
    pub(super) fn remember_windows(&mut self) {
        let Some(path) = self.template.as_ref().and_then(|t| t.state_path.clone()) else {
            return;
        };
        let active = self.active_editor_key();
        let current = self.windows.iter().find(|slot| Some(slot.key) == active);
        let reopen = current.is_none_or(|slot| slot.app.config.restore_folder != Some(false));
        let standalone = current
            .filter(|_| reopen)
            .and_then(|slot| slot.app.standalone_session(true));
        let others: Vec<PathBuf> = (self.windows.iter())
            .filter(|slot| reopen && !slot.app.is_settings_window() && Some(slot.key) != active)
            .filter_map(|slot| slot.app.session_key())
            .collect();
        let settings_view = self
            .windows
            .iter()
            .find(|slot| slot.app.settings.open && !slot.app.window.hidden)
            .map(|slot| slot.app.settings_view_snapshot());
        let (_, result) = State::update(&path, &State::default(), |state| {
            state.others = others;
            state.standalone = standalone;
            if let Some(view) = settings_view {
                state.settings_view = Some(view);
            }
        });
        if let Err(e) = result {
            eprintln!("winc: 无法记下开着的窗口：{e}");
        }
    }

    /// 运行期间记下开着的窗口：各窗口的目录或当前窗口变了时写入状态文件，进程被结束或关机后
    /// 下次启动仍打开它们。当前窗口的目录记入 `State::last`，其余的记入 `State::others`。窗口失去
    /// 焦点时还记下它的现场，以及没有打开目录的窗口中的标签（`State::standalone`）：当前窗口优先，
    /// 其次是最近用过的窗口。
    ///
    /// 每个事件处理完都调用，没变时不分配内存；写入在后台进行，退出时仍由
    /// [`Self::remember_windows`] 记下最终的现场。
    pub(super) fn record_windows(&mut self) {
        let stored = self.template.as_ref().and_then(|t| t.state_path.as_ref());
        if stored.is_none() || self.quitting.is_some() || self.left_screen {
            return;
        }
        let mut left = false;
        for slot in &mut self.windows {
            if std::mem::take(&mut slot.app.window.session_due) {
                slot.app.record_session(false);
                left = true;
            }
        }
        let active = self.active_editor_key();
        let Some(current) = self.windows.iter().find(|slot| Some(slot.key) == active) else {
            return;
        };
        let reopen = current.app.config.restore_folder != Some(false);
        // 当前窗口的目录排在最前，其余按窗口的先后。
        let open = || {
            (self.windows.iter())
                .filter(|slot| reopen && !slot.app.is_settings_window() && !slot.app.window.hidden)
                .filter_map(|slot| Some((Some(slot.key) == active, slot.app.session_path()?)))
        };
        let ordered = open()
            .filter(|(front, _)| *front)
            .chain(open().filter(|(front, _)| !front));
        let standalone_count = (self.windows.iter())
            .filter(|slot| {
                reopen
                    && !slot.app.is_settings_window()
                    && !slot.app.window.hidden
                    && slot.app.session_path().is_none()
            })
            .count();
        let mark = (active, reopen, standalone_count);
        let same_folders = self.recorded_windows.as_ref().is_some_and(|r| {
            ordered
                .clone()
                .map(|(_, folder)| folder)
                .eq(r.folders.iter().map(PathBuf::as_path))
        });
        if !left && same_folders && (self.recorded_windows.as_ref()).is_some_and(|r| r.mark == mark)
        {
            return;
        }
        let head = current.app.session_path().is_some();
        let front = (reopen.then(|| current.app.standalone_session(false))).flatten();
        let standalone = front.or_else(|| {
            (self.windows.iter())
                .filter(|slot| reopen && !slot.app.is_settings_window() && !slot.app.window.hidden)
                .filter_map(|slot| Some((slot.active_at, slot.app.standalone_session(false)?)))
                .max_by_key(|(at, _)| *at)
                .map(|(_, session)| session)
        });
        let unchanged = same_folders
            && self
                .recorded_windows
                .as_ref()
                .is_some_and(|recorded| recorded.head == head && recorded.standalone == standalone);
        let folders = (!unchanged).then(|| match &self.recorded_windows {
            Some(recorded) if same_folders => recorded.folders.clone(),
            _ => ordered.map(|(_, folder)| folder.to_path_buf()).collect(),
        });
        for slot in &mut self.windows {
            if !slot.app.window.hidden {
                slot.app.persist_window_frame();
            }
        }
        let Some(folders) = folders else {
            if let Some(recorded) = &mut self.recorded_windows {
                recorded.mark = mark;
            }
            return;
        };
        self.recorded_windows = Some(RecordedWindows {
            folders: folders.clone(),
            mark,
            head,
            standalone: standalone.clone(),
        });
        let Some(app) = active.and_then(|key| self.by_key(key)) else {
            return;
        };
        // 当前窗口没有目录时，`last` 只在它的目录已不在任何窗口中时才改；设置里关掉了「恢复上次
        // 的会话」时 `folders` 为空，`last` 不动。
        app.update_state(move |state| {
            let kept = (state.last.as_ref()).is_some_and(|last| folders.contains(last));
            if let Some(first) = folders.first()
                && (head || !kept)
            {
                state.last = Some(first.clone());
            }
            state.standalone = standalone;
            // 启动时恢复没有目录的窗口中的标签就不打开 `last`，它和其他目录一样记入 `others`。
            let last = state.last.as_ref().filter(|_| state.standalone.is_none());
            state.others = (folders.into_iter())
                .filter(|folder| Some(folder) != last)
                .collect();
        });
    }
}
