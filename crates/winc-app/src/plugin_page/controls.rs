//! 控件按文字和操作区域计算自然宽度，分段按钮按列换行。

use super::*;
use crate::app::plugins::pages::controls::SelectKind;

/// 紧凑下拉菜单两侧的留白（逻辑像素），与页面其他交互胶囊保持统一的 8px 呼吸感。
pub(crate) const COMPACT_PAD: f32 = 8.0;
/// 紧凑下拉菜单中图标所占的宽度，含与文字之间的间距（逻辑像素）。
pub(crate) const COMPACT_ICON: f32 = 20.0;
/// 紧凑下拉菜单中文字与箭头之间的间距（逻辑像素）。
pub(crate) const COMPACT_GAP: f32 = 4.0;
/// 紧凑下拉菜单箭头的宽度（逻辑像素）。
pub(crate) const COMPACT_CHEVRON: f32 = 8.0;

impl Flow<'_> {
    /// 紧凑下拉菜单按当前值 `text` 定出的宽度，有图标时多留出图标的位置。
    fn compact_width(&mut self, text: &str, icon: bool) -> f32 {
        let text = self.m.text(Font::ui(self.size), text);
        let icon = if icon { COMPACT_ICON } else { 0.0 };
        2.0 * COMPACT_PAD + icon + text + COMPACT_GAP + COMPACT_CHEVRON
    }

    /// 宽 `width` 的控件的说明所占的宽度，最多为整栏的 40%。横排中的控件已按内容定宽，整栏取
    /// 横排的宽度。
    pub(super) fn label_width(&mut self, caption: &Caption, width: f32) -> f32 {
        if caption.label.is_empty() {
            return 0.0;
        }
        let most = (self.row.unwrap_or(width) * 0.4).min(width);
        (self.m.text(Font::ui(self.size), &caption.label).ceil() + 8.0).min(most)
    }

    pub(super) fn control_size(
        &mut self,
        id: &str,
        caption: &Caption,
        widget: &Widget,
        width: f32,
    ) -> (f32, f32, usize) {
        let label = self.label_width(caption, width);
        let room = width - label;
        let mut columns = 1;
        let mut h = BUTTON_H;
        let w = match widget {
            Widget::Check { toggle, .. } => {
                if *toggle {
                    40.0
                } else {
                    BUTTON_H
                }
            }
            Widget::Play { show_repeat, .. } => {
                if *show_repeat {
                    144.0
                } else {
                    116.0
                }
            }
            Widget::Slider {
                vertical: true,
                readout,
                ..
            } => {
                h = 168.0 + if *readout { BUTTON_H } else { 0.0 };
                if *readout { 100.0 } else { BUTTON_H }
            }
            Widget::Slider { .. } => 272.0,
            Widget::Select {
                kind: SelectKind::Menu,
                compact: true,
                icon: Some(_),
                ..
            } => BUTTON_H,
            Widget::Select {
                compact: true,
                options,
                selected,
                icon,
                ..
            } => {
                let at = match self.view.picks.get(id) {
                    Some(pick) => *pick,
                    None => selected.first().copied(),
                };
                let text = at
                    .and_then(|at| options.get(usize::from(at)))
                    .map_or("", String::as_str);
                self.compact_width(text, icon.is_some())
            }
            Widget::Select { kind, options, .. } => {
                let widest = options
                    .iter()
                    .map(|s| self.m.text(Font::ui(self.size), s))
                    .fold(0.0f32, f32::max)
                    .ceil();
                match kind {
                    SelectKind::Dropdown | SelectKind::Menu => (widest + 44.0).max(112.0),
                    SelectKind::Buttons => {
                        let slot = (widest + 24.0).max(48.0);
                        columns = ((room / slot) as usize).clamp(1, options.len());
                        h *= options.len().div_ceil(columns) as f32;
                        slot * columns as f32
                    }
                    _ => {
                        h *= options.len() as f32;
                        (widest + 36.0).max(80.0)
                    }
                }
            }
        };
        ((w + label).ceil().min(width), h, columns)
    }
}
