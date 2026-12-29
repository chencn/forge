//! 插件页面的播放控件、动画时钟和手动定位。

use super::super::pages::{PluginPage, controls::Widget};
use super::*;
use crate::app::plugins::pages::{Anim, AnimState, PluginPages};
use crate::app::plugins::pages::{NodeKind, PageTree};
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};
use winc_config::Json;

/// 动画播放条的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnimButton {
    /// 播放或暂停。
    Toggle,
    /// 前一帧。
    Previous,
    /// 后一帧。
    Next,
    /// 指定进度。
    Scrub,
}

/// 上次绘制时的内容版本、帧和播放参数。
#[derive(Debug)]
struct Clock {
    revision: u64,
    frame: usize,
    anim: Anim,
}

type Playing = HashMap<(DocumentId, Arc<str>), Clock>;

/// 每个窗口最多同时播放一整页的控件。
pub(in crate::app::plugins) const MAX_PLAYERS: usize = super::super::pages::MAX_CONTROLS;

type Player = (u64, Arc<str>);

/// 相同间隔共用一个到期时刻，按标签和控件标识分批推进。
#[derive(Debug)]
struct Schedule {
    due: Instant,
    members: BTreeSet<Player>,
    cursor: Option<Player>,
}

#[derive(Debug, Default)]
pub(in crate::app::plugins) struct Timers {
    playing: Playing,
    drawn: Playing,
    players: HashMap<DocumentId, HashMap<Arc<str>, u32>>,
    schedules: HashMap<u32, Schedule>,
    deadlines: BTreeSet<(Instant, u32)>,
    count: usize,
}

impl Timers {
    /// 同一进程的动画队列只清理一次。
    pub(in crate::app::plugins) fn retire_animations(
        &mut self,
        pages: &PluginPages,
        plugin: Option<&str>,
    ) {
        for clocks in [&mut self.playing, &mut self.drawn] {
            clocks.retain(|(doc, _), _| {
                pages
                    .get(*doc)
                    .is_some_and(|page| plugin.is_some_and(|id| id != page.plugin))
            });
        }
    }

    /// 新的手动播放是否会超出窗口限额。
    pub(super) fn full(&self) -> bool {
        self.count >= MAX_PLAYERS
    }

    /// 局部替换保留范围外的手动播放状态。
    pub(in crate::app::plugins) fn accepts(
        &self,
        page: &PluginPage,
        tree: &PageTree,
        root: Option<&str>,
    ) -> bool {
        let slots = MAX_PLAYERS - self.count + self.players.get(&page.doc).map_or(0, HashMap::len);
        tree.players.len() <= slots
            || tree
                .players
                .iter()
                .filter(|id| {
                    let Some(NodeKind::Control(caption, widget)) =
                        tree.find(id).map(|node| &node.kind)
                    else {
                        return false;
                    };
                    let current = if root.is_some_and(|root| !tree.under(root, id)) {
                        page.controls.patches.get(*id).unwrap_or(widget)
                    } else {
                        widget
                    };
                    !caption.disabled && matches!(current, Widget::Play { playing: true, .. })
                })
                .take(slots + 1)
                .count()
                <= slots
    }

    fn remove(&mut self, doc: DocumentId, id: Arc<str>, interval: u32) {
        let Some(group) = self.schedules.get_mut(&interval) else {
            return;
        };
        if group.members.remove(&(doc.0, id)) {
            self.count -= 1;
        }
        if group.members.is_empty() {
            self.deadlines.remove(&(group.due, interval));
            self.schedules.remove(&interval);
        }
    }

    /// 标签关闭或进程停止时撤销所有播放时刻。
    pub(in crate::app::plugins) fn take_players(&mut self, doc: DocumentId) {
        if let Some(old) = self.players.remove(&doc) {
            for (id, interval) in old {
                self.remove(doc, id, interval);
            }
        }
    }

    /// 未改变间隔的控件保留原时刻和批次位置。
    pub(in crate::app::plugins) fn sync_play(&mut self, page: &PluginPage) {
        let doc = page.doc;
        let PageState::Ready(tree) = &page.state else {
            return self.take_players(doc);
        };
        if page.detached() || tree.players.is_empty() {
            return self.take_players(doc);
        }
        let interval_of = |id: &str| match page.widget(id) {
            Some(Widget::Play {
                interval,
                playing: true,
                ..
            }) => Some(*interval),
            _ => None,
        };
        let mut clocks = self.players.remove(&doc).unwrap_or_default();
        clocks.retain(|id, interval| {
            let keep = interval_of(id) == Some(*interval);
            if !keep {
                self.remove(doc, id.clone(), *interval);
            }
            keep
        });
        let now = Instant::now();
        for id in &tree.players {
            if self.full() {
                break;
            }
            let Some(interval) = interval_of(id) else {
                continue;
            };
            if clocks.contains_key(id) {
                continue;
            }
            let group = self.schedules.entry(interval).or_insert_with(|| {
                let due = now + Duration::from_millis(interval.into());
                self.deadlines.insert((due, interval));
                Schedule {
                    due,
                    members: BTreeSet::new(),
                    cursor: None,
                }
            });
            group.members.insert((doc.0, id.clone()));
            clocks.insert(id.clone(), interval);
            self.count += 1;
        }
        if !clocks.is_empty() {
            if clocks.capacity() > 4 * clocks.len().max(16) {
                clocks.shrink_to_fit();
            }
            self.players.insert(doc, clocks);
        }
    }

    /// 一轮最多处理 512 个控件，同一间隔的其余控件留到下一轮。
    fn step(&mut self, pages: &mut PluginPages, now: Instant) -> (bool, Option<Instant>) {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut redraw = false;
        for _ in 0..512 {
            let Some(&(_, interval)) = self.deadlines.first().filter(|(at, _)| *at <= now) else {
                break;
            };
            let Some(group) = self.schedules.get_mut(&interval) else {
                break;
            };
            let next = match &group.cursor {
                None => group.members.first(),
                Some(last) => group.members.range((Excluded(last), Unbounded)).next(),
            };
            let Some((tab, id)) = next.cloned() else {
                self.deadlines.pop_first();
                group.due = now + Duration::from_millis(interval.into());
                group.cursor = None;
                self.deadlines.insert((group.due, interval));
                continue;
            };
            group.cursor = Some((tab, id.clone()));
            let doc = DocumentId(tab);
            let running = (|| {
                let Some(page) = pages.get_mut(doc) else {
                    return false;
                };
                let Some(widget @ Widget::Play { playing: true, .. }) = page.widget(&id) else {
                    return false;
                };
                let mut patch = widget.clone();
                let Widget::Play {
                    scale,
                    value,
                    playing,
                    repeat,
                    ..
                } = &mut patch
                else {
                    return false;
                };
                let old = *value;
                if old == scale.max && *repeat {
                    *value = scale.min;
                } else {
                    let n = old.get() + scale.step.get();
                    *value = scale.round(n, old.get());
                }
                *playing = (*repeat || *value != scale.max) && old != *value;
                let (next, running) = (*value, *playing);
                page.controls.patches.insert(id.clone(), patch);
                if next != old {
                    pages.queue_change(doc, id.clone(), "value", Json::Number(next.get()));
                }
                redraw = true;
                if !running {
                    pages.queue_change(doc, id.clone(), "playing", Json::Bool(false));
                    return false;
                }

                true
            })();
            if !running {
                self.remove(doc, id.clone(), interval);
                if let Some(clocks) = self.players.get_mut(&doc) {
                    clocks.remove(&id);
                    if clocks.is_empty() {
                        self.players.remove(&doc);
                    }
                }
            }
        }
        (redraw, self.deadlines.first().map(|entry| entry.0))
    }

    /// 动画离开可视区域时取消换帧时刻，返回时从原帧继续。
    pub(in crate::app::plugins) fn finish(&mut self, pages: &mut PluginPages) {
        if self.playing.is_empty() && self.drawn.is_empty() {
            return;
        }
        for (doc, key) in self.playing.keys() {
            if !self.drawn.contains_key(&(*doc, key.clone()))
                && let Some(state) = pages.get_mut(*doc).and_then(|p| p.view.anims.get_mut(key))
            {
                state.next = None;
            }
        }
        std::mem::swap(&mut self.drawn, &mut self.playing);
        self.drawn.clear();
    }
}

impl App {
    /// 登记已经绘制的动画，等待解码期间不计时。
    pub(crate) fn schedule_animation(
        &mut self,
        doc: DocumentId,
        key: &Arc<str>,
        anim: &Anim,
        ready: bool,
    ) {
        if let Some(plugins) = &mut self.plugins
            && let Some(page) = plugins.pages.get_mut(doc).filter(|page| !page.detached())
            && let PageState::Ready(tree) = &page.state
        {
            let state = page
                .view
                .anims
                .entry(key.clone())
                .or_insert_with(|| AnimState::initial(anim));
            if ready && state.playing && !self.settings.open {
                plugins.timers.drawn.insert(
                    (doc, key.clone()),
                    Clock {
                        revision: tree.revision,
                        frame: state.frame,
                        anim: anim.clone(),
                    },
                );
            } else {
                state.next = None;
            }
        }
    }

    /// 推进打开页面中的播放控件和可见动画，返回最近的唤醒时刻。
    pub(in crate::app::plugins) fn page_tick(&mut self, now: Instant) -> Option<Instant> {
        let (redraw, bars) = self.preview.pages.bar_tick(now);
        if redraw {
            self.request_redraw();
        }
        let plugins = self.plugins.as_mut()?;
        if plugins.timers.players.is_empty() {
            return bars.into_iter().chain(self.animation_tick(now)).min();
        }
        let (redraw, wake) = plugins.timers.step(&mut plugins.pages, now);
        if redraw {
            self.request_redraw();
        }
        wake.into_iter()
            .chain(bars)
            .chain(self.animation_tick(now))
            .min()
    }

    /// 推进可见动画，返回最近的换帧时刻。
    fn animation_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.plugins.as_ref()?.timers.playing.is_empty() {
            return None;
        }
        let hidden = self.settings.open || self.unseen();
        let docked = self.shown_docked_pages();
        let plugins = self.plugins.as_mut()?;
        let visible = |doc| {
            docked.contains(&doc) || plugins.previews.visible(&self.editor).any(|id| id == doc)
        };
        if hidden {
            plugins.timers.finish(&mut plugins.pages);
            return None;
        }
        let mut redraw = false;
        let mut wake: Option<Instant> = None;
        plugins.timers.playing.retain(|(doc, key), clock| {
            let Some(page) = plugins.pages.get_mut(*doc) else {
                return false;
            };
            if page.detached()
                || !matches!(&page.state, PageState::Ready(tree) if tree.revision == clock.revision)
            {
                return false;
            }
            let Some(state) = page.view.anims.get_mut(key) else {
                return false;
            };
            if !visible(*doc) {
                state.next = None;
                return false;
            }
            // 上次换帧后的画面尚未绘制时不再前进。
            if state.frame != clock.frame {
                return state.playing;
            }
            redraw |= state.tick(&clock.anim, now);
            if let Some(at) = state.next {
                wake = Some(wake.map_or(at, |soon| soon.min(at)));
            }
            state.playing
        });
        if redraw {
            self.request_redraw();
        }
        wake
    }

    /// 拖动播放条时按指针在条上的相对位置定位。
    pub(in crate::app) fn scrub_page(&mut self, doc: DocumentId, rect: Rect, x: f32) {
        if self.page_visible(doc) {
            let fraction = ((x - rect.x) / rect.w.max(1.0)).clamp(0.0, 1.0);
            self.animation_button(doc, AnimButton::Scrub, fraction);
        }
    }

    /// 操作当前焦点所在的动画。手动定位时暂停播放。
    pub(super) fn animation_button(
        &mut self,
        doc: DocumentId,
        button: AnimButton,
        fraction: f32,
    ) -> bool {
        let Some(page) = self.plugin_page_mut(doc) else {
            return false;
        };
        let Some(key) = page.focus.as_deref() else {
            return false;
        };
        let Some(anim) = page.anim_of(key) else {
            return false;
        };
        let state = page
            .view
            .anims
            .entry(Arc::from(key))
            .or_insert_with(|| AnimState::initial(&anim));
        match button {
            AnimButton::Toggle => state.toggle(&anim),
            AnimButton::Previous | AnimButton::Next => {
                state.playing = false;
                state.step(&anim, button == AnimButton::Previous);
            }
            AnimButton::Scrub => {
                state.frame = (fraction * (anim.frames.len() - 1) as f32).round() as usize;
                state.back = false;
                state.next = None;
                state.playing = false;
            }
        }
        self.request_redraw();
        true
    }
}
