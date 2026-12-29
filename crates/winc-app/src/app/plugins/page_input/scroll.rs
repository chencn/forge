//! 页面的纵向滚动先作用于指针下最内层的容器，剩余位移逐层传递。

use super::super::pages::PageView;
use super::*;
use crate::app::scroll::wheel::WHEEL_GESTURE_GAP;
use std::time::Instant;
use winc_layout::{Scrollbar, scroll_for_thumb};

impl App {
    /// 手动滚动期间不根据内容变化调整视口。
    pub(crate) fn page_scrolling(&self, view: &PageView) -> bool {
        view.scrolled
            .is_some_and(|at| at.elapsed() < WHEEL_GESTURE_GAP)
            || matches!(self.pointer.drag, Drag::Scrollbar { bar, .. } if view.dragged == Some(bar))
    }

    /// 滚动时只改变容器偏移和命中版本，保留排好的各行。
    pub(in crate::app) fn scroll_page_boxes(
        &mut self,
        doc: DocumentId,
        (x, y): (f32, f32),
        mut dy: f32,
    ) {
        let popover = self.hits.page_popover_at(x, y).map(|(rect, _)| rect);
        let (revision, view, ..) = self.page_hit_stamp(doc);
        let Some(page) = self.plugins.as_mut().and_then(|p| p.pages.get_mut(doc)) else {
            return;
        };
        if dy != 0.0 {
            page.view.scrolled = Some(Instant::now());
        }
        for bar in self.preview.pages.bars(doc, revision, view) {
            let Some(id) = &bar.key else { continue };
            if !bar.clip.contains(x, y) {
                continue;
            }
            if let Some(pop) = popover
                && !pop.contains(bar.clip.x + 1.0, bar.clip.y + 1.0)
            {
                continue;
            }
            let offset = page.view.offset(id, bar.max, bar.end);
            let next = (offset - dy).clamp(0.0, bar.max);
            if next != offset {
                dy -= offset - next;
                page.view.set_offset(id, next, bar.max, bar.end);
                if dy.abs() < 0.0001 {
                    return;
                }
            }
        }
        if popover.is_some() {
            return;
        }
        if let Some(bar) = self
            .preview
            .pages
            .bars(doc, revision, view)
            .find(|b| b.key.is_none() && b.clip.contains(x, y))
        {
            page.scroll = (page.scroll - dy).clamp(0.0, bar.max);
        } else {
            self.scroll_page_by(doc, dy);
        }
    }

    /// 拖动时只使用按下的轨道，布局变化后不转移到别的容器。
    pub(in crate::app) fn drag_page_bar(&mut self, bar: Scrollbar, y: f32, grab: f32) {
        let mut shown = self.shown_docked_pages();
        shown.extend(self.preview_page());
        shown.extend(self.editor.active().map(|d| d.id));
        for doc in shown {
            let (revision, view, ..) = self.page_hit_stamp(doc);
            let Some(hit) = self
                .preview
                .pages
                .bars(doc, revision, view)
                .find(|b| b.bar == bar)
            else {
                continue;
            };
            let offset = scroll_for_thumb(hit.track.y, hit.track.h, hit.thumb.h, y, grab, hit.max);
            let Some(page) = self.plugins.as_mut().and_then(|p| p.pages.get_mut(doc)) else {
                return;
            };
            page.view.dragged = Some(bar);
            if let Some(key) = &hit.key {
                page.view.set_offset(key, offset, hit.max, hit.end);
            } else {
                page.scroll = offset;
            }
            self.request_redraw();
            return;
        }
    }
}
