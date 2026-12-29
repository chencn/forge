//! 图片按逻辑尺寸排版，超过列宽或高度上限时等比缩小。

use super::flow::Flow;
use super::{Anim, BUTTON_H, Media};
use crate::app::plugins::pages::MAX_BOX;

impl Flow<'_> {
    /// 返回显示宽高和热点坐标的缩放比例。只指定一边时按原图比例推算另一边。
    pub(super) fn media_box(
        &mut self,
        media: &Media,
        anim: Option<&Anim>,
        room: f32,
    ) -> (f32, f32, f32) {
        let width = anim.and_then(|a| a.width).or(media.width);
        let height = anim.and_then(|a| a.height).or(media.height);
        let (w, h) = match (width.map(|n| n as f32), height.map(|n| n as f32)) {
            (Some(w), Some(h)) => (w, h),
            (width, height) => {
                let (w, h) = self
                    .m
                    .image(&media.source)
                    .0
                    .unwrap_or((room, self.size * 2.0));
                let zoom = width
                    .map(|x| x / w)
                    .or_else(|| height.map(|y| y / h))
                    .unwrap_or(1.0);
                (w * zoom, h * zoom)
            }
        };
        let scale = (room.min(f32::from(MAX_BOX)) / w)
            .min(f32::from(MAX_BOX) / h)
            .min(1.0);
        ((w * scale).max(1.0), (h * scale).max(1.0), scale)
    }

    /// 动画以首帧为准，播放时不改变排版。小图下方给播放条留出宽度。
    pub(super) fn animation_box(&mut self, anim: &Anim, room: f32) -> (f32, f32, f32, f32) {
        let (w, h, scale) = self.media_box(&anim.frames[0], Some(anim), room);
        (w.max(240.0).min(room), h + BUTTON_H + 4.0, w, scale)
    }
}
