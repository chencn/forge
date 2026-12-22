//! 插件工具栏放不下的按钮：排布时收进最左端的「更多」按钮，点击它弹出列出这些按钮的菜单。

use std::borrow::Cow;

use cpui_render::Rect;

use super::*;
use crate::app::input::context_menu::{MenuButton, MenuIcon, MenuTarget, menu_below};
use crate::theme::{BUTTON, TAB_GAP};

/// 工具栏「更多」按钮在按钮区域中使用的序号，不与任何按钮的序号相同。
pub(crate) const MORE_BUTTON: usize = usize::MAX;

/// 菜单中按钮图标的边长（逻辑像素）。
const MENU_ICON_EDGE: f32 = 12.0;

/// 工具栏按钮的排布：显示的按钮及其区域，「更多」按钮的区域以 [`MORE_BUTTON`] 为序号，
/// 以及收进「更多」菜单的按钮。
#[derive(Debug, Default, PartialEq)]
pub(super) struct ToolbarPlacement {
    pub(super) rects: Vec<(Rect, usize)>,
    pub(super) folded: Vec<usize>,
}

/// 在 `area` 中从右向左按顺序排布工具栏按钮 `buttons`（序号与宽度），按钮高 `height`。
///
/// 全部按钮不超过 [`BAR_BUTTONS`] 个且放得下时依次排布。否则在右侧依次放下至多
/// [`BAR_BUTTONS`] 个按钮，遇到第一个放不下的按钮即停止，左侧留出「更多」按钮，其余按钮收进
/// 「更多」菜单。按钮只从左端收起，因此宽度变化时右侧已显示的按钮位置不变。
pub(super) fn place_toolbar(area: Rect, height: f32, buttons: &[(usize, f32)]) -> ToolbarPlacement {
    let mut placement = ToolbarPlacement::default();
    if height <= 0.0 || buttons.is_empty() {
        return placement;
    }
    let total: f32 = buttons
        .iter()
        .map(|&(_, width)| width + TAB_GAP)
        .sum::<f32>()
        - TAB_GAP;
    let fits = buttons.len() <= BAR_BUTTONS && total <= area.w;
    let y = area.y + (area.h - height) / 2.0;
    let mut right = area.right();
    let mut room = if fits {
        area.w + TAB_GAP
    } else {
        area.w - BUTTON
    };
    let mut shown = 0;
    for &(index, width) in buttons {
        if shown == BAR_BUTTONS || room < width + TAB_GAP {
            break;
        }
        placement
            .rects
            .push((Rect::new(right - width, y, width, height), index));
        right -= width + TAB_GAP;
        room -= width + TAB_GAP;
        shown += 1;
    }
    if shown < buttons.len() && area.w >= BUTTON {
        placement
            .rects
            .push((Rect::new(right - BUTTON, y, BUTTON, height), MORE_BUTTON));
        placement.folded = buttons[shown..].iter().map(|&(index, _)| index).collect();
    }
    placement
}

impl App {
    /// 返回收进工具栏「更多」菜单的按钮在工具栏按钮中的序号。
    pub(in crate::app) fn folded_plugin_buttons(&self) -> &[usize] {
        if self.showing_background_pane() {
            return &[];
        }
        self.plugins
            .as_ref()
            .map_or(&[], |plugins| plugins.interface.toolbar_folded.as_slice())
    }

    /// 在工具栏「更多」按钮下方弹出列出收起按钮的菜单，记下各项所指按钮的标识。
    pub(in crate::app) fn open_plugin_overflow_menu(&mut self) {
        let rects = self.plugin_button_rects(ButtonLocation::Toolbar);
        let Some(&(rect, _)) = rects.iter().find(|&&(_, index)| index == MORE_BUTTON) else {
            return;
        };
        let toolbar = (self.contributions()).map_or(&[][..], |all| {
            &all.interface.buttons[ButtonLocation::Toolbar as usize]
        });
        let keys = (self.folded_plugin_buttons().iter())
            .filter_map(|&index| toolbar.get(index))
            .map(|button| button.key.clone())
            .collect();
        if let Some(plugins) = &mut self.plugins {
            plugins.interface.overflow_menu = keys;
        }
        self.open_button_menu(
            MenuButton::PluginOverflow,
            MenuTarget::PluginOverflow,
            menu_below(rect),
        );
    }

    /// 关闭打开着的工具栏「更多」菜单。
    pub(super) fn close_plugin_overflow_menu(&mut self) {
        let open = self.overlays.context_menu.as_ref();
        if open.is_some_and(|menu| menu.target == MenuTarget::PluginOverflow) {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
            self.request_redraw();
        }
    }

    /// 返回工具栏「更多」菜单的各项：每个收起的按钮一项，顺序与工具栏相同。
    pub(in crate::app) fn plugin_overflow_menu_entries(&self) -> Vec<MenuEntry> {
        let count = self
            .plugins
            .as_ref()
            .map_or(0, |plugins| plugins.interface.overflow_menu.len());
        (0..count)
            .map(|slot| MenuEntry::Item(MenuCommand::PluginButton(slot), true))
            .collect()
    }

    /// 返回「更多」菜单第 `slot` 项所指按钮现在在工具栏按钮中的序号。按钮已不在时为 `None`。
    fn overflow_button(&self, slot: usize) -> Option<usize> {
        let key = self.plugins.as_ref()?.interface.overflow_menu.get(slot)?;
        let buttons = &self.contributions()?.interface.buttons[ButtonLocation::Toolbar as usize];
        buttons.iter().position(|button| button.key == *key)
    }

    /// 返回「更多」菜单第 `slot` 项所指按钮现在显示着的数据。
    fn overflow_visible(&self, slot: usize) -> Option<&VisibleButton> {
        let index = self.overflow_button(slot)?;
        (self.visible_plugin_buttons(ButtonLocation::Toolbar).iter())
            .find(|button| button.index == index)
    }

    /// 运行「更多」菜单第 `slot` 项所指的按钮。按钮已不在时不运行。
    pub(in crate::app) fn run_plugin_overflow_entry(&mut self, slot: usize) {
        if let Some(index) = self.overflow_button(slot) {
            self.run_plugin_button(ButtonLocation::Toolbar, index);
        }
    }

    /// 返回「更多」菜单第 `slot` 项的标题，命令正在运行时写作停止它，按钮已不显示时为空串。
    pub(in crate::app) fn plugin_button_title(&self, slot: usize) -> Cow<'_, str> {
        let Some(button) = self.overflow_visible(slot) else {
            return Cow::Borrowed("");
        };
        match self.plugin_button_running(ButtonLocation::Toolbar, button.index) {
            true => Cow::Owned(t!("plugin-button-stop", title = button.title.as_str())),
            false => Cow::Borrowed(button.title.as_str()),
        }
    }

    /// 内置图标按菜单的颜色直接描边，插件自带的 SVG 在蒙版就绪后显示。
    pub(in crate::app) fn plugin_button_icon(&self, slot: usize) -> Option<MenuIcon> {
        let button = self.overflow_visible(slot)?;
        match button.builtin {
            Some(icon) => Some(MenuIcon::Plugin(icon)),
            None => button.pixels.as_ref().map(|_| MenuIcon::PluginButton(slot)),
        }
    }

    /// 在 `slot`（菜单项的图标位）中居中绘制「更多」菜单第 `entry` 项所指按钮的图标，颜色与
    /// 菜单中的其他图标相同。
    pub(crate) fn draw_plugin_button_icon(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        entry: usize,
        slot: Rect,
        clip: Rect,
    ) {
        let Some(pixels) = self
            .overflow_visible(entry)
            .and_then(|button| button.pixels.as_ref())
        else {
            return;
        };
        let pixels = &pixels[0];
        let scale = MENU_ICON_EDGE / pixels.width.max(pixels.height).max(1) as f32;
        let (w, h) = (pixels.width as f32 * scale, pixels.height as f32 * scale);
        let x = slot.x + (slot.w - w) / 2.0;
        let y = slot.y + (slot.h - h) / 2.0;
        let icon = Rect::new(x, y, w, h);
        frame.pixels_scaled(icon, pixels.width, pixels.height, &pixels.rgba, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 返回排布中按钮的序号，「更多」按钮为 [`MORE_BUTTON`]。
    fn indices(placement: &ToolbarPlacement) -> Vec<usize> {
        placement.rects.iter().map(|&(_, index)| index).collect()
    }

    #[test]
    fn toolbar_buttons_fold_from_the_left_and_the_rest_keep_their_place() {
        let area = |w: f32| Rect::new(10.0, 0.0, w, 30.0);
        let widths = [BUTTON, 60.0, BUTTON, 48.0, BUTTON, BUTTON];
        let six: Vec<(usize, f32)> = widths.into_iter().enumerate().collect();

        // 不超过四个且放得下时全部显示，没有「更多」按钮。
        let four = place_toolbar(area(400.0), 24.0, &six[..4]);
        assert_eq!(indices(&four), [0, 1, 2, 3]);
        assert!(four.folded.is_empty());
        let exact: f32 = six[..4].iter().map(|&(_, w)| w + TAB_GAP).sum::<f32>() - TAB_GAP;
        let exact = place_toolbar(area(exact), 24.0, &six[..4]);
        assert_eq!(indices(&exact), [0, 1, 2, 3]);

        // 超过四个时显示前四个，其余收进「更多」菜单，「更多」按钮在显示的按钮左边。
        let wide = place_toolbar(area(400.0), 24.0, &six);
        assert_eq!(indices(&wide), [0, 1, 2, 3, MORE_BUTTON]);
        assert_eq!(wide.folded, [4, 5]);
        let more = wide.rects[4].0;
        assert_eq!(more.right() + TAB_GAP, wide.rects[3].0.x);
        assert_eq!(more.y, 3.0);

        // 区域逐渐变窄时按钮从左端逐个收起，显示的按钮到右端的距离不变，排布不超出区域。
        let offset = |placement: &ToolbarPlacement, w: f32, index: usize| {
            let found = placement.rects.iter().find(|&&(_, i)| i == index);
            area(w).right() - found.unwrap().0.x
        };
        let mut shown = 4;
        for w in (0..=400).rev().map(|w| w as f32) {
            let placement = place_toolbar(area(w), 24.0, &six);
            let mut buttons = indices(&placement);
            let has_more = buttons.last() == Some(&MORE_BUTTON);
            buttons.retain(|&index| index != MORE_BUTTON);
            assert!(buttons.len() <= shown, "{w}");
            shown = buttons.len();
            assert_eq!(buttons, (0..shown).collect::<Vec<_>>(), "{w}");
            for &index in &buttons {
                let kept = offset(&placement, w, index) == offset(&wide, 400.0, index);
                assert!(kept, "{w}");
            }
            // 连「更多」按钮也放不下时不显示任何按钮。
            assert_eq!(has_more, w >= BUTTON, "{w}");
            let folded = if has_more { shown..6 } else { 0..0 };
            assert_eq!(placement.folded, folded.collect::<Vec<_>>(), "{w}");
            let inside = placement.rects.iter().all(|&(rect, _)| rect.x >= 10.0);
            assert!(inside, "{w}");
        }
        assert_eq!(shown, 0);
    }
}
