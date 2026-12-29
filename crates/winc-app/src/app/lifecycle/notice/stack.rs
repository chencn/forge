//! 右上角的提示栈：同时显示的提示、各自的期限、来源和出现与消失的过渡。
//!
//! 新提示排在最上面。带来源（[`NoticeKey`]）的提示同一来源只有一条，更新时原地替换文字；
//! 没有来源的提示与已显示的某条种类、文字、说明和按钮均相同时只延长那一条的期限。同时显示的
//! 提示超过 [`MAX_SHOWN`] 条时，最早的一条有期限的提示提前收起。没有来源的提示记入历史；警告
//! 和出错未经查看即收起时记为错过。时刻和动画时钟由调用方传入。

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::{NoticeAction, NoticeKind};
use crate::app::animation::Clock;

/// 同时显示的提示最多的条数（3 条）。
///
/// 取自调参：每条高 36 逻辑像素（带说明的加高一行），3 条连同间距约占 130 至 180 逻辑像素，
/// 不遮住编辑区上部的大半；常驻的提示（正在进行的事情）不计入上限，不被提前收起。
pub(super) const MAX_SHOWN: usize = 3;

/// 历史中保留的提示最多的条数（50 条）：只保留本窗口最近的提示，更早的移除。
const HISTORY_LEN: usize = 50;

/// 指针停在提示上时，每条有期限的提示至少还保留的时间（2 秒）。
///
/// 取自调参：指针移开后留出把指针移回按钮或读完余下文字的时间。
const HOLD: Duration = Duration::from_secs(2);

/// 提示的来源：同一来源同时只有一条提示，由来源更新和撤下。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKey {
    /// 到远端主机的连接。
    Connect,
    /// 文件树中的复制和下载。
    Copy,
    /// 可以打开的项目文件。
    ProjectFile,
    /// 隐藏状态栏时改为提示的状态栏消息：与状态栏中一样只有一条，新消息替换旧消息。
    Flash,
    /// 正在为本地仓库建立 Git `commit-graph` 索引。
    GitCommitGraph,
}

/// 当前宽度和字号下各行在说明中的字节范围。
#[derive(Debug, Clone, Copy)]
struct Wrapped {
    room: f32,
    size: f32,
    rows: [(usize, usize); 9],
}

/// 栈中的一条提示。
#[derive(Debug, Clone)]
pub struct Notice {
    /// 在本窗口中唯一的编号，点击按钮和关闭时据此找到这一条。
    pub id: u64,
    /// 提示的来源；没有来源的提示为 `None`。
    pub key: Option<NoticeKey>,
    /// 提示的种类。
    pub kind: NoticeKind,
    /// 提示的消息。
    pub text: String,
    /// 消息下方以次要文字显示的说明；没有说明时为 `None`。
    pub detail: Option<String>,
    /// 提示条上的按钮。
    pub action: Option<NoticeAction>,
    /// 到期收起的时刻；常驻的提示为 `None`。
    until: Option<Instant>,
    /// 出现的动画；结束后为 `None`。
    pub entering: Option<Clock>,
    /// 收起时淡出的动画；正在显示的提示为 `None`。
    pub leaving: Option<Clock>,
    /// 指针是否在提示上停留过。
    seen: bool,
    wrapped: Cell<Option<Wrapped>>,
}

impl Notice {
    /// 只在说明、可用宽度或字号变化时重新计算换行位置。
    pub(crate) fn wrapped_rows(
        &self,
        room: f32,
        size: f32,
        measure: impl FnOnce(&str) -> [(usize, usize); 9],
    ) -> [(usize, usize); 9] {
        if let Some(cached) = self.wrapped.get()
            && cached.room == room
            && cached.size == size
        {
            return cached.rows;
        }
        let rows = measure(self.detail.as_deref().unwrap_or_default());
        self.wrapped.set(Some(Wrapped { room, size, rows }));
        rows
    }

    /// 是否正在显示：没有在淡出。
    pub fn live(&self) -> bool {
        self.leaving.is_none()
    }

    /// 是否说明正在进行的事情：左侧显示转动的图标，而不是种类的图标。
    pub fn busy(&self) -> bool {
        self.action.as_ref().is_some_and(NoticeAction::in_progress)
    }
}

/// 一条新提示的内容。
pub(in crate::app) struct Posted {
    /// 提示的来源。
    pub key: Option<NoticeKey>,
    /// 提示的种类。
    pub kind: NoticeKind,
    /// 提示的消息。
    pub text: String,
    /// 消息下方的说明。
    pub detail: Option<String>,
    /// 提示条上的按钮。
    pub action: Option<NoticeAction>,
    /// 显示的时长；常驻的提示为 `None`。
    pub life: Option<Duration>,
}

/// 历史中的一条提示。
#[derive(Debug, Clone)]
pub struct Logged {
    pub(super) id: usize,
    /// 提示的种类。
    pub kind: NoticeKind,
    /// 提示的消息。
    pub text: String,
    /// 提示条上的按钮。
    pub action: Option<NoticeAction>,
    /// 显示的时刻。
    pub at: Instant,
}

/// 右上角的提示栈，排在前面的在上面（较新）。
#[derive(Default)]
pub struct Notices {
    /// 栈中的提示，包括正在淡出的。
    cards: Vec<Notice>,
    /// 下一条提示的编号。
    next_id: u64,
    /// 显示过的没有来源的提示，较新的在前。
    history: VecDeque<Logged>,
    next_logged: usize,
    /// 未经查看即收起的提示中最严重的种类（警告或出错）；查看历史后清除。
    missed: Option<NoticeKind>,
}

impl Notices {
    /// 显示提示 `posted`，返回该提示的编号。
    ///
    /// `now` 是当前时刻；`enter`、`leave` 是新提示出现和被挤出的提示淡出的时钟，关闭动画时为
    /// `None`（被挤出的提示立即移除）。
    pub(in crate::app) fn post(
        &mut self,
        posted: Posted,
        now: Instant,
        enter: Option<Clock>,
        leave: Option<Clock>,
    ) -> u64 {
        let until = posted.life.map(|life| now + life);
        let same = |card: &Notice| {
            card.live()
                && match posted.key {
                    Some(key) => card.key == Some(key),
                    None if matches!(posted.action, Some(NoticeAction::OpenConfig(..))) => {
                        matches!(card.action, Some(NoticeAction::OpenConfig(..)))
                    }
                    None => {
                        card.key.is_none()
                            && card.kind == posted.kind
                            && card.text == posted.text
                            && card.detail == posted.detail
                            && card.action == posted.action
                    }
                }
        };
        let existing = self.cards.iter().position(same);
        // 同一文本可以原地更新，但新一轮授权需要新的按钮身份和历史记录。
        let new_request = existing.is_some_and(|i| match (&self.cards[i].action, &posted.action) {
            (
                Some(NoticeAction::AllowProjectPlugin(old)),
                Some(NoticeAction::AllowProjectPlugin(new)),
            ) => !std::sync::Arc::ptr_eq(old, new),
            (
                Some(NoticeAction::GrantPluginPermissions(old)),
                Some(NoticeAction::GrantPluginPermissions(new)),
            ) => !std::sync::Arc::ptr_eq(old, new),
            _ => false,
        });
        if (existing.is_none() || new_request) && posted.key.is_none() && posted.life.is_some() {
            self.history.push_front(Logged {
                id: self.next_logged,
                kind: posted.kind,
                text: posted.text.clone(),
                action: posted.action.clone(),
                at: now,
            });
            self.next_logged += 1;
            self.history.truncate(HISTORY_LEN);
        }
        // 同一来源或内容相同：原地更新，不重新播放出现的动画。
        if let Some(i) = existing {
            if new_request {
                self.cards[i].id = self.next_id;
                self.cards[i].seen = false;
                self.next_id += 1;
            }
            let card = &mut self.cards[i];
            card.kind = posted.kind;
            card.text = posted.text;
            if card.detail != posted.detail {
                card.wrapped.set(None);
                card.detail = posted.detail;
            }
            card.action = posted.action;
            card.until = until;
            return card.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.cards.insert(
            0,
            Notice {
                id,
                key: posted.key,
                kind: posted.kind,
                text: posted.text,
                detail: posted.detail,
                action: posted.action,
                until,
                entering: enter,
                leaving: None,
                seen: false,
                wrapped: Cell::new(None),
            },
        );
        let timed = |card: &Notice| card.live() && card.until.is_some();
        let shown = self.cards.iter().filter(|card| timed(card)).count();
        if shown > MAX_SHOWN
            && let Some(oldest) = self.cards.iter().rposition(timed)
        {
            self.retire(oldest, leave);
        }
        id
    }

    /// 收起第 `index` 条提示：有时钟时淡出，否则立即移除。
    fn leave(&mut self, index: usize, clock: Option<Clock>) {
        match clock {
            Some(clock) => {
                let card = &mut self.cards[index];
                card.leaving = Some(clock);
                card.until = None;
            }
            None => {
                self.cards.remove(index);
            }
        }
    }

    /// 收起未经用户处理的第 `index` 条提示（到期或被挤出）：警告和出错未经查看时记为错过。
    fn retire(&mut self, index: usize, clock: Option<Clock>) {
        let card = &self.cards[index];
        if matches!(card.kind, NoticeKind::Warning | NoticeKind::Error) && !card.seen {
            self.missed = Some(match self.missed {
                Some(NoticeKind::Error) => NoticeKind::Error,
                _ => card.kind,
            });
        }
        self.leave(index, clock);
    }

    /// 收起编号为 `id` 的提示，`clock` 为淡出的时钟；返回是否找到了正在显示的这一条。
    pub(in crate::app) fn close(&mut self, id: u64, clock: Option<Clock>) -> bool {
        let index = self
            .cards
            .iter()
            .position(|card| card.id == id && card.live());
        index.inspect(|&index| self.leave(index, clock)).is_some()
    }

    /// 收起来源为 `key` 的提示，`clock` 为淡出的时钟；返回是否找到了正在显示的这一条。
    pub(in crate::app) fn dismiss(&mut self, key: NoticeKey, clock: Option<Clock>) -> bool {
        let index = (self.cards.iter()).position(|card| card.key == Some(key) && card.live());
        index.inspect(|&index| self.leave(index, clock)).is_some()
    }

    /// 收起按钮为 `action` 的各条提示，`clock` 为淡出的时钟，返回是否有提示收起。
    pub(in crate::app) fn dismiss_action(
        &mut self,
        action: &NoticeAction,
        clock: Option<Clock>,
    ) -> bool {
        let mut changed = false;
        while let Some(index) =
            (self.cards.iter()).position(|card| card.live() && card.action.as_ref() == Some(action))
        {
            self.leave(index, clock);
            changed = true;
        }
        changed
    }

    /// 收起到期的提示，`clock` 为淡出的时钟；返回是否有提示收起。
    pub(in crate::app) fn expire(&mut self, now: Instant, clock: Option<Clock>) -> bool {
        let mut changed = false;
        while let Some(index) = (self.cards.iter())
            .position(|card| card.live() && card.until.is_some_and(|until| now >= until))
        {
            self.retire(index, clock);
            changed = true;
        }
        changed
    }

    /// 指针停在提示上：有期限的提示至少再保留 [`HOLD`]，各条记为已查看。
    pub(in crate::app) fn hold(&mut self, now: Instant) {
        for card in &mut self.cards {
            card.seen = true;
            if let Some(until) = &mut card.until {
                *until = (*until).max(now + HOLD);
            }
        }
    }

    /// 结束已完成的动画：移除淡出完毕的提示；返回是否还有动画在进行。
    pub(in crate::app) fn settle(&mut self) -> bool {
        self.cards
            .retain(|card| !card.leaving.is_some_and(|clock| clock.done()));
        for card in &mut self.cards {
            if card.entering.is_some_and(|clock| clock.done()) {
                card.entering = None;
            }
        }
        self.animating()
    }

    /// 是否有动画在进行：提示出现或淡出。
    pub(in crate::app) fn animating(&self) -> bool {
        (self.cards.iter()).any(|card| card.entering.is_some() || !card.live())
    }

    /// 是否有显示转动图标的提示。
    pub(in crate::app) fn spinning(&self) -> bool {
        self.cards.iter().any(Notice::busy)
    }

    /// 返回下一条提示到期的时刻；没有有期限的提示时返回 `None`。
    pub(in crate::app) fn next_due(&self) -> Option<Instant> {
        self.cards.iter().filter_map(|card| card.until).min()
    }

    /// 返回显示过的没有来源的提示，较新的在前。
    pub(crate) fn history(&self) -> &VecDeque<Logged> {
        &self.history
    }

    /// 返回未经查看即收起的提示中最严重的种类；没有错过的警告和出错时返回 `None`。
    pub(crate) fn missed(&self) -> Option<NoticeKind> {
        self.missed
    }

    /// 历史已经查看：清除错过的记录。
    pub(in crate::app) fn reviewed(&mut self) {
        self.missed = None;
    }

    /// 返回栈中的全部提示（包括正在淡出的），较新的在前。
    pub(crate) fn cards(&self) -> &[Notice] {
        &self.cards
    }

    /// 是否正在显示来源为 `key` 的提示。
    pub(in crate::app) fn shows(&self, key: NoticeKey) -> bool {
        (self.cards.iter()).any(|card| card.key == Some(key) && card.live())
    }

    /// 立即移除编号为 `id`、正在显示的提示，返回它的按钮。
    pub(in crate::app) fn take_action(&mut self, id: u64) -> Option<NoticeAction> {
        let index = self
            .cards
            .iter()
            .position(|card| card.id == id && card.live())?;
        self.cards.remove(index).action
    }
}

/// 测试中检查和清除提示的方法。
#[cfg(test)]
impl Notices {
    /// 立即移除全部提示。
    #[cfg(unix)]
    pub(crate) fn clear(&mut self) {
        self.cards.clear();
    }

    /// 返回最新一条正在显示的提示。
    pub(crate) fn top(&self) -> Option<&Notice> {
        self.cards.iter().find(|card| card.live())
    }

    /// 返回最新一条正在显示的提示的消息。
    pub(crate) fn text(&self) -> Option<&str> {
        self.top().map(|card| card.text.as_str())
    }

    /// 返回最新一条正在显示的提示的种类。
    pub(crate) fn kind(&self) -> Option<NoticeKind> {
        self.top().map(|card| card.kind)
    }

    /// 返回最新一条正在显示的提示的按钮。
    #[cfg(all(test, unix))]
    pub(crate) fn action(&self) -> Option<&NoticeAction> {
        self.top().and_then(|card| card.action.as_ref())
    }

    /// 是否没有正在显示的提示。
    pub(crate) fn is_empty(&self) -> bool {
        self.top().is_none()
    }

    /// 立即移除最新一条正在显示的提示，返回它的消息。
    pub(crate) fn take_text(&mut self) -> Option<String> {
        let index = self.cards.iter().position(Notice::live)?;
        Some(self.cards.remove(index).text)
    }
}
