//! 页面与容器的滚动条。按绘制顺序保存几何，内层先处理滚轮。

use super::*;
use crate::app::{App, Reveal, ThumbLook};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use winc_layout::{Scrollbar, scrollbar_thumb};

/// 一条可见的滚动条。
#[derive(Debug)]
pub(crate) struct PageBar {
    /// 用于拖动的实例标识。
    pub bar: Scrollbar,
    /// 容器的标识，页面本身为空。
    pub key: Option<Arc<str>>,
    /// 容器是否在末尾跟随新增内容。
    pub end: bool,
    /// 完整轨道。
    pub track: Rect,
    /// 与外层视口的交集。
    pub clip: Rect,
    /// 滑块的绘制范围。
    pub thumb: Rect,
    /// 最大滚动量。
    pub max: f32,
    reveal: Reveal,
}

/// 一份布局按可见容器数复用滚动条，轨道随页面移动。
#[derive(Default, Debug)]
pub(crate) struct PageBars {
    items: Vec<PageBar>,
    used: usize,
    active: Option<(Arc<str>, Scrollbar, Reveal)>,
    wake: Option<Instant>,
}

impl PageBars {
    /// 记录可滚动区域并计算滑块的显示状态。
    pub(crate) fn show(
        &mut self,
        app: &mut App,
        container: Option<(&Arc<str>, bool)>,
        track: Rect,
        clip: Rect,
        scroll: f32,
        max: f32,
    ) -> Option<(Rect, ThumbLook)> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let thumb = scrollbar_thumb(track, scroll, track.h + max)?;
        let key = container.map(|(id, _)| id);
        let previous = self.items.get(self.used).filter(|b| b.key.as_ref() == key);
        let (bar, mut reveal) = match previous {
            Some(b) => (b.bar, b.reveal),
            None => self
                .active
                .as_ref()
                .filter(|(id, ..)| Some(id) == key)
                .map(|(_, bar, reveal)| (*bar, *reveal))
                .unwrap_or_else(|| {
                    (
                        Scrollbar::Page(SERIAL.fetch_add(1, Ordering::Relaxed)),
                        Reveal::default(),
                    )
                }),
        };
        let active = app.scrollbar_active(bar);
        let look = app.thumb_look(&mut reveal, 0, scroll, Some(track), active, active);
        if reveal.animating() {
            app.request_redraw();
        }
        if let Some(at) = reveal.deadline().filter(|at| *at > Instant::now()) {
            self.schedule(at);
        }
        let item = PageBar {
            bar,
            key: key.cloned(),
            end: container.is_some_and(|(_, end)| end),
            track,
            clip: track.intersect(clip),
            thumb,
            max,
            reveal,
        };
        if self.used == self.items.len() {
            self.items.push(item);
        } else {
            self.items[self.used] = item;
        }
        self.used += 1;
        Some((thumb, look))
    }

    /// 与滚动条共用下一次唤醒时刻。
    pub(crate) fn schedule(&mut self, at: Instant) {
        self.wake = Some(self.wake.map_or(at, |old| old.min(at)));
    }

    /// 开始记录本帧的滚动条。
    pub(crate) fn begin(&mut self, app: &App) {
        // 外层滚动时可见子容器的数量会变化，拖动中的轨道按标识复用。
        self.active = self.items.iter().find_map(|item| {
            let id = item.key.as_ref()?;
            app.scrollbar_active(item.bar)
                .then(|| (id.clone(), item.bar, item.reveal))
        });
        self.used = 0;
        self.wake = None;
    }

    /// 丢弃已经离开视口的滚动条。
    pub(crate) fn finish(&mut self) {
        self.items.truncate(self.used);
        self.active = None;
    }
}

impl PageLayouts {
    /// 返回与上次绘制的内容及显示版本相符的滚动条。
    pub(crate) fn bars(
        &self,
        doc: DocumentId,
        revision: u64,
        view: u64,
    ) -> impl Iterator<Item = &PageBar> {
        self.entries
            .iter()
            .filter(move |layout| {
                layout.doc == doc && layout.key.revision == revision && layout.key.view == view
            })
            .flat_map(|layout| &layout.bars.items)
    }

    /// 处理保持显示结束时的唤醒。
    pub(crate) fn bar_tick(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let mut redraw = false;
        let next = self
            .entries
            .iter_mut()
            .filter_map(|layout| {
                let at = layout.bars.wake?;
                if now >= at {
                    redraw = true;
                    layout.bars.wake = None;
                    None
                } else {
                    Some(at)
                }
            })
            .min();
        (redraw, next)
    }
}
