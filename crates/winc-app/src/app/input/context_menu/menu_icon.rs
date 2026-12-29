//! 菜单项左边的图标：各命令使用的图标种类、图标位的尺寸，以及绘制为菜单使用的图像。

use super::*;
use crate::app::plugins::sidebar_pages::PageTabSymbol;

/// 文件图标高 15 逻辑像素，描边图标的笔画也可能超过 12 逻辑像素。使用完整的方形图标位，
/// 避免生成系统菜单图片时裁掉边缘。
const SQUARE_ICON: (f32, f32) = (16.0, 16.0);

/// 菜单项左边的图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuIcon {
    /// 最近打开的目录：与文件树中的目录相同的图标和颜色。
    Folder,
    /// 最近打开的一组目录：两个叠放的目录。
    Folders,
    /// 远端主机。
    Server,
    /// 标签列表的第几项：标签上的图标（文件类型图标，日志标签为 Git 图标）。
    Tab(usize),
    /// 目录菜单中的文件、语言菜单中的语言：文件类型的记号和它在深色、浅色配色下的颜色（同
    /// 文件树）。
    File(icons::FileGlyph, [u32; 2]),
    /// 插件为其文件名提供了图标的文件：插件图标的序号，以及图标尚未栅格化时使用的记号和颜色。
    PluginFile(usize, icons::FileGlyph, [u32; 2]),
    /// 插件工具栏「更多」菜单第几项所指按钮的图标。
    PluginButton(usize),
    /// 运行配置条目（`run.list` 的下标）：与运行下拉同一套类型图标，
    /// Java 配置同样优先画主类源文件图标。
    Run(usize),
    /// 插件标注菜单第几项的图标。
    PluginNote(usize),
    /// 描边图标：图标集里的一个图标。
    Stroke(icons::Icon),
    /// 写作命令的图形：与斜杠命令列表里的一样。
    Writing(icons::WritingGlyph),
}

impl MenuIcon {
    /// 图标位的逻辑尺寸（宽，高）。
    pub(crate) fn size(self) -> (f32, f32) {
        match self {
            MenuIcon::Tab(_)
            | MenuIcon::File(..)
            | MenuIcon::PluginFile(..)
            | MenuIcon::Stroke(_)
            | MenuIcon::PluginNote(_)
            | MenuIcon::PluginButton(_) => SQUARE_ICON,
            MenuIcon::Folder
            | MenuIcon::Folders
            | MenuIcon::Server
            | MenuIcon::Run(_)
            | MenuIcon::Writing(..) => MENU_ICON,
        }
    }
}

impl App {
    /// 返回菜单项左边的图标：最近的目录用目录图标，工作树用分支图标，标签列表用标签上的图标，
    /// 语言用这种语言的文件的图标；其他命令没有图标。
    pub(in crate::app) fn menu_icon_kind(&self, command: MenuCommand) -> Option<MenuIcon> {
        match command {
            MenuCommand::OpenRecent(i)
            | MenuCommand::OpenRecentInNewWindow(i)
            | MenuCommand::RemoveRecentFolder(i) => {
                let folder = self.state.recent.get(i)?;
                Some(self.recent_menu_icon(folder))
            }
            MenuCommand::OpenGroup(i) => self
                .state
                .recent
                .get(i)
                .map(|folder| self.recent_menu_icon(folder)),
            MenuCommand::GroupFolder(..) => Some(MenuIcon::Folder),
            MenuCommand::ShowTab(i) | MenuCommand::CompareWithTab(i) => {
                self.editor.documents.get(i).map(|_| MenuIcon::Tab(i))
            }
            MenuCommand::UseLanguage(_) | MenuCommand::UsePlainText => {
                let language = match command {
                    MenuCommand::UseLanguage(i) => self.editor.languages().get(i).copied()?,
                    _ => winc_syntax::detect(""),
                };
                let (glyph, colors) = winc_theme::language_kind(language);
                Some(MenuIcon::File(glyph, colors))
            }
            MenuCommand::PluginContribution(i) => self.plugin_menu_icon(i).map(MenuIcon::Stroke),
            MenuCommand::RunSelect(i) => self.run.list.get(i).map(|_| MenuIcon::Run(i)),
            // 运行配置下拉底部两条：扳手（编辑程序配置）与环形箭头（重新识别）。
            MenuCommand::RunEdit => Some(MenuIcon::Stroke(icons::Icon::Wrench)),
            MenuCommand::RunRescan => Some(MenuIcon::Stroke(icons::Icon::Refresh)),
            MenuCommand::PluginButton(i) => self.plugin_button_icon(i),
            MenuCommand::PageOption(i) => {
                self.note_menu_icon(i)?;
                Some(MenuIcon::PluginNote(i))
            }
            // 块把手菜单里的各项：复制、剪切、粘贴、删除、插入块与转换的目标。
            MenuCommand::MarkdownBlock(op) => op.icon(),
            _ => None,
        }
    }

    /// 返回文件名 `name` 在菜单中的图标：插件提供了图标时带有插件图标的序号。
    pub(crate) fn file_menu_icon(&self, name: &str) -> MenuIcon {
        let (glyph, colors) = winc_theme::file_kind(name);
        match self.plugin_file_icon(name) {
            Some(index) => MenuIcon::PluginFile(index, glyph, colors),
            None => MenuIcon::File(glyph, colors),
        }
    }

    /// 打开着的插件标注菜单第 `index` 项的图标。
    fn note_menu_icon(&self, index: usize) -> Option<PageTabSymbol> {
        match &self.overlays.context_menu.as_ref()?.target {
            MenuTarget::PluginNotes(menu) => menu.icon(index),
            _ => None,
        }
    }

    fn recent_menu_icon(&self, folder: &Path) -> MenuIcon {
        if crate::app::recent_host(folder).is_some() {
            MenuIcon::Server
        } else if self.recent_group(folder).is_some() {
            MenuIcon::Folders
        } else {
            MenuIcon::Folder
        }
    }

    /// 在 `(x, y)`（图标位的左上角）绘制菜单项图标 `icon`，图标位的尺寸见
    /// [`MenuIcon::size`]。
    ///
    /// 窗口的深浅外观跟随主题，菜单跟随窗口，因此图标颜色与菜单的深浅外观一致。
    pub(crate) fn draw_menu_icon(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        icon: MenuIcon,
        at: (f32, f32),
        clip: Rect,
    ) {
        self.draw_menu_icon_tinted(frame, icon, at, None, clip);
    }

    /// 同 [`App::draw_menu_icon`]，但对单色描边类图标（`Stroke`、`Writing`、`Server`）优先使用
    /// 指定的 `tint` 颜色（例如悬停、禁用、危险或激活态）。
    pub(crate) fn draw_menu_icon_tinted(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        icon: MenuIcon,
        (x, y): (f32, f32),
        tint: Option<cpui_render::Color>,
        clip: Rect,
    ) {
        let (w, h) = icon.size();
        let monochrome = tint.unwrap_or(self.palette.text_muted);
        match icon {
            MenuIcon::Server => icons::server(frame, (x + w / 2.0, y + h / 2.0), monochrome, clip),
            MenuIcon::Run(index) => {
                // 与运行下拉、顶栏选择器、运行会话页签同一套画法：13 号、类型色，
                // Java 配置优先主类源文件图标。悬停/禁用色不改类型色，下拉里也不改。
                let center = (x + w / 2.0, y + h / 2.0);
                if let Some(entry) = self.run.list.get(index) {
                    crate::view::draw_run_config_icon(self, frame, entry, center, 13.0, clip);
                }
            }
            MenuIcon::PluginButton(index) => {
                self.draw_plugin_button_icon(frame, index, Rect::new(x, y, w, h), clip);
            }
            MenuIcon::PluginNote(index) => {
                if let Some(icon) = self.note_menu_icon(index) {
                    let center = (x + w / 2.0, y + h / 2.0);
                    self.draw_page_tab_symbol(frame, &icon, center, monochrome, clip);
                }
            }
            MenuIcon::Folder => icons::folder(frame, (x, y), false, self.palette.folder, clip),
            MenuIcon::Folders => icons::folders(frame, (x, y), self.palette.folder, clip),
            MenuIcon::File(glyph, [dark, light]) => {
                let color = cpui_render::Color::hex(if self.palette.dark { dark } else { light });
                // 文件图标 12 × 15。
                icons::file(frame, (x + 2.0, y + 0.5), glyph, color, clip);
            }
            MenuIcon::PluginFile(index, glyph, [dark, light]) => {
                if !self.draw_plugin_file_icon(frame, index, (x + w / 2.0, y + h / 2.0), clip) {
                    let color =
                        cpui_render::Color::hex(if self.palette.dark { dark } else { light });
                    icons::file(frame, (x + 2.0, y + 0.5), glyph, color, clip);
                }
            }
            MenuIcon::Stroke(icon) => {
                icons::stroke(frame, icon, (x + w / 2.0, y + h / 2.0), monochrome, clip);
            }
            MenuIcon::Writing(glyph) => {
                icons::writing(frame, (x + w / 2.0, y + h / 2.0), glyph, monochrome, clip);
            }
            MenuIcon::Tab(i) => {
                let Some(doc) = self.editor.documents.get(i) else {
                    return;
                };
                if doc.log.is_some() {
                    icons::git(
                        frame,
                        (x + w / 2.0, y + h / 2.0),
                        1.0,
                        self.palette.accent,
                        clip,
                    );
                } else if doc.run_pane {
                    icons::forge::play_outline(
                        frame,
                        (x + w / 2.0, y + h / 2.0),
                        13.0,
                        monochrome,
                        clip,
                    );
                } else if doc.terminal {
                    icons::terminal(frame, (x + w / 2.0, y + h / 2.0), monochrome, clip);
                } else if crate::app::plugins::page_input::is_page(doc) {
                    let center = (x + w / 2.0, y + h / 2.0);
                    self.draw_page_tab_icon(frame, doc, center, monochrome, clip);
                } else {
                    let name = crate::app::workspace::tab_names::tab_icon_name(doc);
                    let center = (x + 2.0 + icons::FILE_WIDTH / 2.0, y + 8.0);
                    let plugin = self.plugin_file_icon(&name);
                    if !plugin.is_some_and(|i| self.draw_plugin_file_icon(frame, i, center, clip)) {
                        let (glyph, color) = self.palette.file_icon(&name);
                        // 文件图标 12 × 15。
                        icons::file(frame, (x + 2.0, y + 0.5), glyph, color, clip);
                    }
                }
            }
        }
    }

    /// 返回菜单项 `command` 的图标的逻辑尺寸（宽，高）；没有图标时为 [`MENU_ICON`]。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn menu_icon_size(&self, command: MenuCommand) -> (f32, f32) {
        (self.menu_icon_kind(command)).map_or(MENU_ICON, MenuIcon::size)
    }

    /// 子菜单这一行左边的图标：块菜单的「转换为提示块」用提示块图标，其余子菜单按首项取（打开
    /// 整个目录组时用那一项的图标）。
    pub(in crate::app) fn submenu_icon(&self, items: &[MenuEntry]) -> Option<MenuIcon> {
        if block::is_block_menu(items) {
            return Some(MenuIcon::Writing(crate::icons::WritingGlyph::Callout));
        }
        super::submenu_lead(items).and_then(|c| self.menu_icon_kind(c))
    }

    /// 把菜单项 `command` 的图标画成图片，交给系统菜单；没有图标或没有渲染器时为 `None`。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn menu_icon(&mut self, command: MenuCommand) -> Option<Snapshot> {
        self.menu_icon_image(self.menu_icon_kind(command)?)
    }

    /// 把图标 `icon` 画成图片，交给系统菜单，没有渲染器时为 `None`。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn menu_icon_image(&mut self, icon: MenuIcon) -> Option<Snapshot> {
        let (w, h) = icon.size();
        let clip = Rect::new(0.0, 0.0, w, h);
        let mut renderer = self.frame.renderer.take()?;
        let image = renderer.draw_transparent(w, h, |frame| {
            if let MenuIcon::PluginNote(index) = icon {
                if let Some(symbol) = self.note_menu_icon(index) {
                    let center = (w / 2.0, h / 2.0);
                    self.draw_menu_symbol(frame, &symbol, center, self.palette.text_muted, clip);
                }
            } else {
                self.draw_menu_icon(frame, icon, (0.0, 0.0), clip);
            }
        });
        self.frame.renderer = Some(renderer);
        Some(image)
    }
}
