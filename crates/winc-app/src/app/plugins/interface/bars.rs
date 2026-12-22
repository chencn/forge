//! 缓存当前文档可用的插件按钮和绘制所需的数据。

use cpui_render::{Color, Font, Rect};
use winc_preview::image::Pixels;

use super::icons::{ICON_EDGE, tinted};
use super::overflow::{MORE_BUTTON, place_toolbar};
use super::selection::SelectionKey;
use super::*;
use crate::theme::{BUTTON, BUTTON_SMALL, TAB_GAP};

type ButtonId = (ButtonLocation, usize);

#[derive(Debug, PartialEq, Eq)]
struct ButtonContext {
    doc: DocumentId,
    language: &'static str,
    path: Option<PathBuf>,
    root: Option<PathBuf>,
    pending: bool,
    selection: Option<(u64, winc_core::Selection)>,
    platform: Option<Platform>,
    focus: Focus,
    modules: [bool; 4],
    readonly: bool,
    renaming: bool,
}

#[derive(Debug)]
pub(crate) struct VisibleButton {
    pub(crate) index: usize,
    pub(crate) title: String,
    pub(crate) width: f32,
    pub(crate) icon: bool,
    pub(crate) pixels: Option<[Pixels; 2]>,
}

#[derive(Debug, Default)]
pub(in crate::app) struct WindowInterface {
    pub(super) root: Option<RootEntries>,
    pub(super) large_selection: Option<LargeSelection>,
    pub(super) selection_requested: Option<SelectionKey>,
    pub(super) root_requested: Option<(PathBuf, Instant)>,
    /// 最近一次检查根目录时使用的路径模式。
    pub(super) root_patterns: BTreeSet<String>,
    /// 最近一次检查根目录时是否读取了仓库远程地址中的主机。
    pub(super) root_git_hosts: bool,
    /// 最近一次检查根目录时查找的候选路径。
    pub(super) root_candidates: BTreeSet<super::super::candidates::Candidate>,
    context: Option<ButtonContext>,
    buttons: [Vec<VisibleButton>; ButtonLocation::COUNT],
    tab_rects: Vec<(Rect, usize)>,
    toolbar_rects: Vec<(Rect, usize)>,
    /// 收进工具栏「更多」菜单的按钮。
    pub(super) toolbar_folded: Vec<usize>,
    /// 打开着的「更多」菜单各项所指按钮的标识，下标即菜单项的参数。
    pub(super) overflow_menu: Vec<super::ButtonKey>,
    pressed: Option<ButtonId>,
    scale: u32,
    icon_request: Option<Instant>,
    masks: [Vec<Option<Arc<Pixels>>>; ButtonLocation::COUNT],
    appearance: Option<(Color, Color, f32, f32, u64)>,
}

impl WindowInterface {
    pub(super) fn invalidate_buttons(&mut self) {
        self.appearance = None;
    }
}

impl App {
    pub(in crate::app) fn invalidate_plugin_interface(&mut self) {
        let had_menu = self.overlays.context_menu.as_ref().is_some_and(|menu| {
            fn has_plugin(entries: &[MenuEntry]) -> bool {
                entries.iter().any(|entry| match entry {
                    MenuEntry::Item(MenuCommand::PluginContribution(_), _) => true,
                    MenuEntry::Submenu(_, entries) => has_plugin(entries),
                    _ => false,
                })
            }
            has_plugin(&menu.entries)
        });
        if had_menu {
            self.overlays.context_menu = None;
        }
        self.close_plugin_overflow_menu();
        self.hits.plugin_status.clear();
        if let Some(plugins) = &mut self.plugins {
            let ui = &mut plugins.interface;
            ui.invalidate_buttons();
            ui.scale = 0;
            ui.icon_request = None;
            ui.buttons.iter_mut().for_each(Vec::clear);
            ui.tab_rects.clear();
            ui.toolbar_rects.clear();
            ui.toolbar_folded.clear();
            ui.masks.iter_mut().for_each(Vec::clear);
            ui.pressed = None;
            let active = &plugins.active.interface;
            let root = self.editor.root();
            if !active.tracks_root()
                || ui.root_patterns != active.project_files
                || ui.root_git_hosts != active.git_hosts
                || ui.root_candidates != active.candidates
                || ui.root_requested.as_ref().map(|(path, _)| path.as_path()) != root
            {
                self.load_plugin_root();
            }
        }
    }

    pub(in crate::app) fn sync_plugin_buttons(&mut self) {
        let Some(plugins) = &self.plugins else { return };
        let all = &plugins.active.interface;
        if all.buttons.iter().all(Vec::is_empty) || self.showing_background_pane() {
            return;
        }

        let scale = self.frame.renderer.as_ref().map_or_else(
            || {
                self.window
                    .handle
                    .as_ref()
                    .map_or(1.0, |win| win.scale_factor() as f32)
                    * self.zoom()
            },
            |renderer| renderer.scale(),
        );
        let edge = (ICON_EDGE * scale).round().clamp(1.0, 256.0) as u32;
        self.request_plugin_icons(edge);
        let Some(plugins) = &self.plugins else { return };
        let all = &plugins.active.interface;
        let appearance = (
            self.palette.text_muted,
            self.palette.text,
            self.fonts.ui,
            self.fonts.ui_small,
            self.frame.fonts.revision(),
        );
        let modules = [
            self.terminal_enabled(),
            self.git_enabled(),
            self.remote_enabled(),
            self.lsp_enabled(),
        ];
        let at = PluginTarget::Active;
        let platform = self.plugin_command_context_at(at).platform();
        let selection = all.buttons_need_selection;
        let active = self.plugin_button_document();
        let ui = &plugins.interface;
        let unchanged = match (active, &ui.context) {
            (None, None) => true,
            (Some(doc), Some(old)) => {
                old.doc == doc.id
                    && old.language == doc.highlighter.language().id
                    && old.path == doc.path
                    && old.root.as_deref() == self.editor.root()
                    && old.pending == doc.is_pending()
                    && old.selection == selection.then_some((doc.revision, doc.selection))
                    && old.platform == platform
                    && old.focus == self.focus
                    && old.modules == modules
                    && old.readonly == doc.readonly_reason().is_some()
                    && old.renaming == self.lsp_renaming()
            }
            _ => false,
        };
        let colors_changed = ui.appearance != Some(appearance);
        if !unchanged || colors_changed {
            let input = self.interface_input(at, platform);
            let context = active.map(|doc| ButtonContext {
                doc: doc.id,
                language: doc.highlighter.language().id,
                path: doc.path.clone(),
                root: self.editor.root().map(Path::to_path_buf),
                pending: doc.is_pending(),
                selection: selection.then_some((doc.revision, doc.selection)),
                platform,
                focus: self.focus,
                modules,
                readonly: doc.readonly_reason().is_some(),
                renaming: self.lsp_renaming(),
            });
            // 按插件 id 和清单中的顺序取前几个条件成立的按钮，取够后不再判断其余按钮的条件。
            // 工具栏取全部条件成立的按钮，放不下的收进「更多」菜单。
            let make = |bar: usize| {
                let limit = match bar == ButtonLocation::Toolbar as usize {
                    true => usize::MAX,
                    false => super::BAR_BUTTONS,
                };
                all.buttons[bar]
                    .iter()
                    .enumerate()
                    .filter_map(|(index, button)| {
                        let entry = &button.entry;
                        if context.is_none()
                            || self.plugin_entry_hidden(entry, &input, at).is_some()
                        {
                            return None;
                        }
                        let title = entry.title.clone()?;
                        let icon = button.icon.is_some();
                        let width = if icon {
                            BUTTON
                        } else {
                            let size = if bar == ButtonLocation::TabBar as usize {
                                self.fonts.ui
                            } else {
                                self.fonts.ui_small
                            };
                            (self.fonts().measure(Font::ui(size), &title) + TAB_GAP * 2.0)
                                .clamp(BUTTON, BUTTON * 5.0)
                        };
                        let pixels = ui.masks[bar]
                            .get(index)
                            .and_then(Option::as_ref)
                            .map(|mask| [tinted(mask, appearance.0), tinted(mask, appearance.1)]);
                        Some(VisibleButton {
                            index,
                            title,
                            width,
                            icon,
                            pixels,
                        })
                    })
                    .take(limit)
                    .collect()
            };
            let buttons = std::array::from_fn(make);
            if let Some(plugins) = &mut self.plugins {
                let ui = &mut plugins.interface;
                if ui.context.as_ref().map(|old| old.doc) != context.as_ref().map(|new| new.doc) {
                    ui.pressed = None;
                }
                ui.context = context;
                ui.appearance = Some(appearance);
                ui.buttons = buttons;
            }
        }
    }

    /// 返回插件按钮所针对的文档：当前标签中的文档，终端和日志除外。
    pub(in crate::app::plugins) fn plugin_button_document(&self) -> Option<&winc_editor::Document> {
        (self.editor.active()).filter(|doc| !doc.terminal && doc.log.is_none())
    }

    fn request_plugin_icons(&mut self, edge: u32) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        if ui.scale == edge
            || plugins
                .active
                .interface
                .buttons
                .iter()
                .flatten()
                .all(|b| b.icon.is_none())
        {
            return;
        }
        ui.scale = edge;
        let requested = Instant::now();
        ui.icon_request = Some(requested);
        let icons = plugins
            .active
            .interface
            .buttons
            .each_ref()
            .map(|bar| bar.iter().map(|b| b.icon.clone()).collect::<Vec<_>>());
        let render = move || IconResult {
            requested,
            masks: icons.map(|bar| bar.into_iter().map(|icon| Some(icon?.mask(edge))).collect()),
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginIcons(render()));
            });
        } else {
            self.receive_plugin_icons(render());
        }
    }

    pub(in crate::app) fn receive_plugin_icons(&mut self, icons: IconResult) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        if ui.icon_request == Some(icons.requested) {
            ui.masks = icons.masks;
            ui.appearance = None;
            self.request_redraw();
        }
    }

    pub(crate) fn visible_plugin_buttons(&self, bar: ButtonLocation) -> &[VisibleButton] {
        self.plugins
            .as_ref()
            .map_or(&[], |p| p.interface.buttons[bar as usize].as_slice())
    }

    pub(crate) fn plugin_button_rects(&self, bar: ButtonLocation) -> &[(Rect, usize)] {
        match bar {
            ButtonLocation::StatusBar => &self.hits.plugin_status,
            _ if self.showing_background_pane() => &[],
            ButtonLocation::TabBar => self
                .plugins
                .as_ref()
                .map_or(&[], |plugins| plugins.interface.tab_rects.as_slice()),
            ButtonLocation::Toolbar => self
                .plugins
                .as_ref()
                .map_or(&[], |plugins| plugins.interface.toolbar_rects.as_slice()),
            // 侧栏插件按钮的绘制与命中尚未接线。
            ButtonLocation::Sidebar => &[],
        }
    }

    pub(in crate::app) fn place_plugin_buttons(&mut self) {
        if self.showing_background_pane() {
            return;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        let area = &mut self.layout.tabs;
        let reserve = BUTTON * 3.0;
        ui.tab_rects.clear();
        for button in &ui.buttons[ButtonLocation::TabBar as usize] {
            if area.w < button.width + reserve {
                break;
            }
            let y = area.y + (area.h - BUTTON) / 2.0;
            let rect = Rect::new(area.right() - button.width, y, button.width, BUTTON);
            area.w -= button.width + TAB_GAP;
            ui.tab_rects.push((rect, button.index));
        }
        let bar = self.layout.plugin_toolbar;
        let buttons: Vec<(usize, f32)> = (ui.buttons[ButtonLocation::Toolbar as usize].iter())
            .map(|button| (button.index, button.width))
            .collect();
        let placement = place_toolbar(bar.inset(TAB_GAP, 0.0), BUTTON_SMALL.min(bar.h), &buttons);
        ui.toolbar_rects = placement.rects;
        let folded_changed = ui.toolbar_folded != placement.folded;
        ui.toolbar_folded = placement.folded;
        if folded_changed {
            self.close_plugin_overflow_menu();
        }
    }

    /// 返回位于该点的插件按钮。只返回当前显示列表中的按钮，按钮区域尚未随列表更新时也是如此。
    pub(in crate::app) fn plugin_button_at(&self, x: f32, y: f32) -> Option<ButtonId> {
        let hit =
            |bar| crate::layout::hit(self.plugin_button_rects(bar), x, y).map(|index| (bar, index));
        hit(ButtonLocation::TabBar)
            .or_else(|| hit(ButtonLocation::Toolbar))
            .or_else(|| {
                (self.status_bar_shown() && !self.vim_prompt_open())
                    .then(|| hit(ButtonLocation::StatusBar))
                    .flatten()
            })
            .filter(|&(bar, index)| {
                index == MORE_BUTTON
                    || (self.visible_plugin_buttons(bar).iter()).any(|button| button.index == index)
            })
    }

    pub(crate) fn plugin_button_pressed(&self, bar: ButtonLocation, index: usize) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|p| p.interface.pressed == Some((bar, index)))
    }

    /// 按下插件按钮。按下工具栏的「更多」按钮时随即弹出收起按钮的菜单。
    pub(in crate::app) fn press_plugin_button(&mut self, bar: ButtonLocation, index: usize) {
        if index == MORE_BUTTON {
            self.open_plugin_overflow_menu();
        } else if let Some(plugins) = &mut self.plugins {
            plugins.interface.pressed = Some((bar, index));
            self.request_redraw();
        }
    }

    pub(in crate::app) fn release_plugin_button(&mut self) -> bool {
        let Some(pressed) = self
            .plugins
            .as_mut()
            .and_then(|p| p.interface.pressed.take())
        else {
            return false;
        };
        let (x, y) = self.pointer.mouse;
        if self.plugin_button_at(x, y) == Some(pressed) {
            let (bar, index) = pressed;
            self.run_plugin_button(bar, index);
        }
        self.request_redraw();
        true
    }

    /// 返回栏 `bar` 上第 `index` 个按钮运行的插件命令的完整标识，按钮不运行插件命令时为
    /// `None`。
    pub(in crate::app) fn plugin_button_command(
        &self,
        bar: ButtonLocation,
        index: usize,
    ) -> Option<&str> {
        let all = self.contributions()?;
        match all.interface.buttons[bar as usize].get(index)?.entry.target {
            Target::Command(command) => Some(all.commands.get(command)?.id.as_str()),
            _ => None,
        }
    }

    /// 栏 `bar` 上第 `index` 个按钮是否显示为可停止：它的命令有按下按钮时会停止的运行（见
    /// [`App::stop_button_command`]）。
    pub(crate) fn plugin_button_running(&self, bar: ButtonLocation, index: usize) -> bool {
        (self.plugin_button_command(bar, index)).is_some_and(|id| self.button_command_running(id))
    }

    /// 是否有显示着的插件按钮显示为可停止，需要逐帧转动按钮上的圆弧。
    pub(crate) fn plugin_buttons_spinning(&self) -> bool {
        [
            ButtonLocation::TabBar,
            ButtonLocation::Toolbar,
            ButtonLocation::StatusBar,
        ]
        .into_iter()
        .any(|bar| {
            (self.plugin_button_rects(bar).iter())
                .any(|&(_, index)| index != MORE_BUTTON && self.plugin_button_running(bar, index))
        })
    }

    /// 运行栏 `bar` 上第 `index` 个按钮的目标，按钮的显示条件已不成立时不运行。按着 `⌥` 时
    /// 强制运行。按钮显示为可停止时改为停止这些运行。
    pub(in crate::app) fn run_plugin_button(&mut self, bar: ButtonLocation, index: usize) {
        if let Some(id) = self.plugin_button_command(bar, index).map(str::to_owned)
            && self.stop_button_command(&id)
        {
            return;
        }
        let at = PluginTarget::Active;
        if let Some(button) = self
            .contributions()
            .and_then(|all| all.interface.buttons[bar as usize].get(index))
            && button
                .entry
                .when
                .matches(&self.interface_input(at, self.plugin_command_context_at(at).platform()))
        {
            let force = self.alt_held();
            self.run_interface_target(button.entry.target.clone(), at, force);
        }
    }

    pub(crate) fn plugin_button_tooltip(
        &self,
        bar: ButtonLocation,
        index: usize,
    ) -> Option<(Rect, String)> {
        let hits = self.plugin_button_rects(bar);
        let rect = hits.iter().find(|(_, i)| *i == index)?.0;
        if index == MORE_BUTTON {
            return Some((rect, t!("workspace-tip-more-buttons").to_owned()));
        }
        let button = self
            .visible_plugin_buttons(bar)
            .iter()
            .find(|b| b.index == index)?;
        if self.plugin_button_running(bar, index) {
            return Some((
                rect,
                t!("plugin-button-stop", title = button.title.as_str()),
            ));
        }
        Some((rect, button.title.clone()))
    }
}
