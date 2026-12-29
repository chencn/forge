//! macOS 系统菜单项的准备：先算好标题、快捷键、图标和勾选状态，再借给 `AppKit`。

#[cfg(target_os = "macos")]
use super::*;

/// 菜单中一项需要的数据，由 `Prepared` 持有，弹出菜单时借给系统菜单。
#[cfg(target_os = "macos")]
pub(super) struct Prepared {
    label: MenuLabel,
    /// 快捷键的按键字符和修饰键位。
    key: (String, usize),
    icon: Option<Snapshot>,
    /// 图标的逻辑尺寸（宽，高）。
    icon_size: (f32, f32),
    enabled: bool,
    checked: bool,
    /// 是否为不可选中的分组标题（[`MenuEntry::Header`]）。
    header: bool,
    /// 按住 `⌥` 时代替前一项（[`MenuEntry::Alternate`]）。
    alternate: bool,
    tag: isize,
    children: Vec<Option<Prepared>>,
}

#[cfg(target_os = "macos")]
impl Prepared {
    pub(super) fn item(&self) -> crate::macos::MenuItem<'_> {
        crate::macos::MenuItem {
            title: &self.label.title,
            subtitle: self.label.subtitle.as_deref(),
            tooltip: self.label.tooltip.as_deref(),
            icon: self.icon.as_ref().map(|image| crate::macos::MenuIcon {
                image,
                size: self.icon_size,
            }),
            key: &self.key.0,
            modifiers: self.key.1,
            enabled: self.enabled,
            checked: self.checked,
            header: self.header,
            alternate: self.alternate,
            tag: self.tag,
            submenu: self
                .children
                .iter()
                .map(|c| c.as_ref().map(Prepared::item))
                .collect(),
        }
    }
}

#[cfg(target_os = "macos")]
impl App {
    /// 先算好各菜单项需要的数据（标题、快捷键、图标、是否打勾），再借给系统菜单。
    ///
    /// 菜单项按显示顺序从 1 起编号，和 [`MenuEntry::command_at`] 数的一样。
    /// `numbered` 是已经编到的号。
    pub(super) fn prepare_menu(
        &mut self,
        entries: &[MenuEntry],
        context: Context,
        numbered: &mut isize,
    ) -> Vec<Option<Prepared>> {
        use crate::macos::key_equivalent;

        entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Item(command, enabled) | MenuEntry::Alternate(command, enabled) => {
                    Some(Prepared {
                        tag: {
                            *numbered += 1;
                            *numbered
                        },
                        label: self.menu_label(*command),
                        key: command
                            .shortcut(context)
                            .and_then(key_equivalent)
                            .unwrap_or_default(),
                        icon: self.menu_icon(*command),
                        icon_size: self.menu_icon_size(*command),
                        enabled: *enabled,
                        checked: self.menu_checked(*command),
                        header: false,
                        alternate: matches!(entry, MenuEntry::Alternate(..)),
                        children: Vec::new(),
                    })
                }
                MenuEntry::Submenu(title, items) => {
                    let icon = self.submenu_icon(items);
                    let image = icon.and_then(|icon| self.menu_icon_image(icon));
                    Some(Prepared {
                        label: self.submenu_label(title, items),
                        key: Default::default(),
                        icon: image,
                        icon_size: icon.map_or(MENU_ICON, MenuIcon::size),
                        enabled: true,
                        checked: false,
                        header: false,
                        alternate: false,
                        tag: 0,
                        children: self.prepare_menu(items, context, numbered),
                    })
                }
                MenuEntry::Grid(commands) => {
                    *numbered += commands.len() as isize;
                    None
                }
                MenuEntry::Header(title) => Some(Prepared {
                    label: MenuLabel::plain(title),
                    key: Default::default(),
                    icon: None,
                    icon_size: MENU_ICON,
                    enabled: false,
                    checked: false,
                    header: true,
                    alternate: false,
                    tag: 0,
                    children: Vec::new(),
                }),
                MenuEntry::Separator => None,
            })
            .collect()
    }
}
