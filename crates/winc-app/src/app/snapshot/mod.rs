//! 离屏界面的测试：把界面绘制到内存而不是窗口，各子模块共用的辅助函数也定义在这里。
//!
//! 子模块按被测功能划分；本模块提供目录样本、离屏渲染、鼠标与键盘操作、截图等辅助函数。

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use cpui_render::{Color, Frame, Rect, Renderer, Snapshot};
use winit::dpi::PhysicalPosition;
use winit::event::{MouseButton, MouseScrollDelta};

use super::input::context_menu::MenuTarget;
use super::*;
use crate::layout::{
    RowAction, Setting, SettingsPage, SettingsPart, SidebarView, StepperParts, THEME_CHOICES,
    icon_tile, row_actions, theme_tile,
};

mod editor;
#[cfg(unix)]
mod git;
mod git_layout;
mod input;
#[cfg(unix)]
mod lsp;
mod preview;
#[cfg(unix)]
mod remote;
mod selected;
mod settings;
mod table;
#[cfg(unix)]
mod terminal;
mod terminal_area;
mod tiny;
mod windows;
mod workspace;

/// 离屏渲染的逻辑尺寸（宽、高，逻辑像素）。
///
/// 取新窗口的初始大小，截图的布局与真实窗口一致。
const SIZE: (f32, f32) = (1280.0, 820.0);

/// 离屏渲染的缩放倍数（物理像素每逻辑像素）。
///
/// 取 2：Retina 屏的默认缩放倍数，图片与滚动条的像素断言按这个倍数计算。
const SCALE: f32 = 2.0;

/// 本进程中各测试目录名（[`sample_folder`] 的 `name`）属于哪个测试。
static FOLDER_OWNERS: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// 记下测试目录 `name` 属于当前的测试；已属于另一个测试时 panic。
///
/// 两个测试用同一个名字时，并行运行会互相删掉对方的目录，失败只在碰巧同时运行时出现。测试
/// 线程以测试名命名；只用一个线程运行时测试在主线程上，无法区分，不检查。
fn claim_folder(name: &str) {
    let test = std::thread::current().name().unwrap_or("main").to_owned();
    if test == "main" {
        return;
    }
    let mut owners = FOLDER_OWNERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let owner = owners
        .entry(name.to_owned())
        .or_insert_with(|| test.clone());
    assert_eq!(*owner, test, "测试目录 `{name}` 已被另一个测试使用");
}

/// 创建测试用的目录并返回其真实路径（macOS 的临时目录 `/var` 是指向 `/private/var` 的链接）。
///
/// 内容固定为一组覆盖常见情形的文件：普通文本、名字很长的文件（文件树里放不下，用于截短与
/// 悬停展开）、几种按名字识别图标的文件、`src` 子目录，以及含 NUL 字节的 `data.bin`。进程号
/// 放在上一级目录名中：`name` 对应的目录名会绘制到界面上，不含进程号截图才能逐像素相同。
fn sample_folder(name: &str) -> PathBuf {
    claim_folder(name);
    let temp = std::env::temp_dir();
    let dir = winc_config::files::canonicalize(&temp)
        .unwrap_or(temp)
        .join(format!("winc-snapshot-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let code = "fn main() {\n    println!(\"hello\");\n}\n";
    let files = [
        "a.txt",
        "img_CubLwUlc3Adg-NoCRm7Qz2Kp.txt",
        "img_WNoiTOenBOrb4lcV1xYt8.json",
        "short.rs",
        "Cargo.toml",
        "Dockerfile",
    ];

    for file in files {
        std::fs::write(dir.join(file), code).unwrap();
    }

    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), code).unwrap();

    std::fs::write(dir.join("data.bin"), [1, 0, 2, 3]).unwrap();
    dir
}

/// 打开 `path`（目录或文件），按给定主题准备好一个画进内存的界面。
///
/// `path` 为文件时，按命令行打开文件的流程先打开其所在目录，再打开该文件。
fn app_with(path: &Path, dark: bool) -> App {
    let mut app = blank_app(dark);
    if !path.is_dir()
        && let Some(parent) = path.parent()
    {
        app.open_path(parent);
    }
    app.open_path(path);
    app
}

/// 创建刚启动时的离屏界面：没有打开的目录，没有标签，没有历史记录。
fn blank_app(dark: bool) -> App {
    let mut cold = None;
    let mut app = App::for_test_with(Editor::default(), Config::default(), |set| {
        let renderer = Renderer::offscreen_with(SIZE.0, SIZE.1, SCALE, Color::hex(0), set)
            .unwrap()
            .with_threads(1);
        let fonts = renderer.font_system().clone();
        cold = Some(renderer);
        fonts
    });
    app.palette = Arc::clone(&app.themes.list(dark)[0].palette);
    app.frame.renderer = Some(if let Some(mut renderer) = cold {
        renderer.set_background(app.palette.frame_bg);
        OffscreenRenderer {
            renderer: Some(renderer),
            pooled: true,
            drawn: false,
        }
    } else {
        offscreen(&app, SIZE, SCALE)
    });
    // 日志的测试按编辑区模式写：日志是编辑区的标签。Git 面板（默认的面板模式）由
    // `git::panel` 的测试另外检查。配置不改：设置页的测试按全部取默认值检查。
    app.git.panel.docked = false;
    app.measure_fonts();
    app.relayout();
    app
}

thread_local! {
    static OFFSCREEN_POOL: RefCell<Vec<Renderer>> = const { RefCell::new(Vec::new()) };
}

/// 测试渲染器。仅通过 `offscreen` 创建的标准单缓冲渲染器可归还。
pub(in crate::app) struct OffscreenRenderer {
    renderer: Option<Renderer>,
    pooled: bool,
    drawn: bool,
}

impl OffscreenRenderer {
    /// 包装自行创建的渲染器，保留其缓冲区设置。
    pub(in crate::app) fn unpooled(renderer: Renderer) -> Self {
        Self {
            renderer: Some(renderer),
            pooled: false,
            drawn: false,
        }
    }

    /// 绘制帧并记录是否已替换缓冲中的旧画面。
    pub(in crate::app) fn draw(&mut self, paint: impl FnMut(&mut Frame<'_>)) -> bool {
        let drawn = self.deref_mut().draw(paint);
        self.drawn |= drawn;
        drawn
    }

    /// 返回最近一次完成的离屏画面。借出的缓冲在首次绘制前显示空画面。
    pub(in crate::app) fn snapshot(&self) -> Option<&Snapshot> {
        static BLANK: LazyLock<Snapshot> = LazyLock::new(|| {
            let (width, height) = ((SIZE.0 * SCALE) as u32, (SIZE.1 * SCALE) as u32);
            Snapshot {
                pixels: vec![0; (width * height) as usize],
                width,
                height,
            }
        });
        if self.pooled && !self.drawn {
            Some(&BLANK)
        } else {
            self.deref().snapshot()
        }
    }
}

impl Deref for OffscreenRenderer {
    type Target = Renderer;

    fn deref(&self) -> &Renderer {
        self.renderer.as_ref().unwrap()
    }
}

impl DerefMut for OffscreenRenderer {
    fn deref_mut(&mut self) -> &mut Renderer {
        self.renderer.as_mut().unwrap()
    }
}

impl Drop for OffscreenRenderer {
    fn drop(&mut self) {
        if self.pooled && !std::thread::panicking() {
            let mut renderer = self.renderer.take().unwrap();
            renderer.set_zoom(1.0);
            if renderer.scale() == SCALE && renderer.logical_size() == SIZE {
                let _ = OFFSCREEN_POOL.try_with(|pool| {
                    let mut pool = pool.borrow_mut();
                    if pool.len() < 2 {
                        pool.push(renderer);
                    }
                });
            }
        }
    }
}

/// 创建离屏渲染器，逻辑尺寸为 `size`，与应用共用字体。
///
/// # Panics
///
/// 无法创建离屏渲染器时 panic。
fn offscreen(app: &App, size: (f32, f32), scale: f32) -> OffscreenRenderer {
    let (w, h) = size;
    let pooled = size == SIZE && scale == SCALE;
    let cached = if pooled {
        OFFSCREEN_POOL.with(|pool| pool.borrow_mut().pop())
    } else {
        None
    };
    let mut renderer = if let Some(mut renderer) = cached {
        renderer.set_background(app.palette.frame_bg);
        renderer.set_zoom(1.0);
        renderer.set_wallpaper(None);
        renderer.set_foreground(true);
        renderer.set_occluded(false);
        // 清除尚未消费的覆盖和底色声明，强制下一帧重绘整个画面。
        renderer.cover_next_frame(Rect::new(0.0, 0.0, 0.0, 0.0));
        renderer.base_next_frame(&[]);
        renderer.invalidate();
        renderer
    } else {
        Renderer::offscreen(w, h, scale, app.palette.frame_bg)
            .unwrap()
            .with_threads(1)
    };
    renderer.set_font_system(app.frame.fonts.clone());
    OffscreenRenderer {
        renderer: Some(renderer),
        pooled,
        drawn: false,
    }
}

/// 返回文件树中第一个名字以 `prefix` 开头的行的行号（从 0 起）。
///
/// # Panics
///
/// 没有工作区或没有匹配的行时 panic。
fn row_of(app: &App, prefix: &str) -> usize {
    let rows = app.editor.workspace.as_ref().unwrap().rows();
    rows.iter()
        .position(|e| e.name.starts_with(prefix))
        .unwrap()
}

/// 绘制一帧。
///
/// 首帧确定悬停目标和文件树的横向滚动范围，也可能同步读出 Git 差异的基准。
pub(super) fn paint(app: &mut App) {
    let scroll_x = app.panels.tree.scroll_x;
    let bases = app.git.changes.loaded_head_bases();
    paint_once(app);
    let hover = app.hover_at(app.pointer.mouse.0, app.pointer.mouse.1);
    if hover != app.pointer.hover
        || scroll_x != app.panels.tree.scroll_x
        || bases != app.git.changes.loaded_head_bases()
    {
        app.pointer.hover = hover;
        draw(app);
    }
}

/// 只绘制一帧，不重新计算悬停：在这一帧开始的动画，画面就是它的第一帧，与机器快慢无关。
pub(super) fn paint_once(app: &mut App) {
    app.vim_sync();
    app.relayout();
    draw(app);
}

/// 声明底色矩形并绘制一帧。
fn draw(app: &mut App) {
    let mut renderer = app.frame.renderer.take().unwrap();
    app.declare_base(&mut renderer);
    renderer.draw(|frame| view::draw(app, frame));
    app.frame.renderer = Some(renderer);
}

/// 直接删除 `path`（文件或目录），不移入废纸篓，避免测试在用户的废纸篓中留下内容。
fn delete_for_test(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// 在 `(x, y)` 处按下并释放右键。
///
/// 测试中没有窗口，系统菜单不会真正弹出；菜单内容保存在 `app.overlays.context_menu` 中，
/// 可用 [`menu_commands`] 读取。
fn right_click(app: &mut App, (x, y): (f32, f32)) {
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Right);
    app.on_mouse_up(MouseButton::Right);
}

/// 返回当前菜单中的全部命令及其是否可用，按显示顺序排列，包含子菜单中的命令。
///
/// # Panics
///
/// 当前没有菜单时 panic。
fn menu_commands(app: &App) -> Vec<(MenuCommand, bool)> {
    fn flatten(
        entries: &[crate::app::input::context_menu::MenuEntry],
        out: &mut Vec<(MenuCommand, bool)>,
    ) {
        for entry in entries {
            match entry {
                crate::app::input::context_menu::MenuEntry::Item(c, enabled)
                | crate::app::input::context_menu::MenuEntry::Alternate(c, enabled) => {
                    out.push((*c, *enabled))
                }
                crate::app::input::context_menu::MenuEntry::Submenu(_, items) => {
                    flatten(items, out)
                }
                crate::app::input::context_menu::MenuEntry::Grid(commands) => {
                    out.extend(commands.iter().map(|c| (*c, true)));
                }
                crate::app::input::context_menu::MenuEntry::Separator => {}
            }
        }
    }
    let mut out = Vec::new();
    flatten(
        &app.overlays.context_menu.as_ref().unwrap().entries,
        &mut out,
    );
    out
}

/// 返回文件树第 `index` 行（从 0 起）的点击位置：垂直居中，横向距树区域左边缘 80 逻辑像素。
fn tree_row_center(app: &App, index: usize) -> (f32, f32) {
    let tree = app.layout.tree;
    (
        tree.x + 80.0,
        tree.y + index as f32 * TREE_ROW + TREE_ROW / 2.0,
    )
}

/// 绘制一帧并保存为 `{name}.png`，并将文件路径输出到标准错误。
///
/// 目录取环境变量 `WINC_SNAPSHOT_DIR`；未设置时使用系统临时目录下的 `winc-snapshots`。
fn shoot(app: &mut App, name: &str) {
    paint(app);
    let renderer = app.frame.renderer.take().unwrap();

    let dir = std::env::var_os("WINC_SNAPSHOT_DIR").map_or_else(
        || std::env::temp_dir().join("winc-snapshots"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.png"));
    write_png(&path, renderer.snapshot().unwrap()).unwrap();
    app.frame.renderer = Some(renderer);
    eprintln!("{}", path.display());
}

/// 绘制一帧；设置了 `WINC_SNAPSHOT_DIR` 时另存为截图 `name`（见 [`shoot`]）。
///
/// 供平时运行的测试顺带留图。整窗截图未压缩，调试构建下写一张约需 1 秒（本机实测），没有要求
/// 时只绘制。
fn shoot_if_asked(app: &mut App, name: &str) {
    if std::env::var_os("WINC_SNAPSHOT_DIR").is_some() {
        shoot(app, name);
    } else {
        paint(app);
    }
}

/// 创建全局搜索测试用的目录：在 [`sample_folder`] 的基础上，`src/main.rs`、`src/config.rs`、
/// `Cargo.toml` 都含有 `config`（`Config` 在不区分大小写时匹配）。
fn search_folder(name: &str) -> PathBuf {
    let dir = sample_folder(name);
    std::fs::write(
        dir.join("src/main.rs"),
        "fn main() {\n    let config = load_config();\n    println!(\"{config:?}\");\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/config.rs"),
        "pub struct Config;\n\npub fn load_config() -> Config {\n    Config\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"config-demo\"\n",
    )
    .unwrap();
    dir
}

/// 等待后台搜索完成，接收结果并绘制一帧。
fn finish_search(app: &mut App) {
    app.panels.global.engine.wait();
    app.poll_global();
    paint(app);
}

/// 返回设置浮层中 `part` 的中心点。
///
/// 几何数据来自 `settings_layout`，与绘制、点击使用同一份布局。
fn settings_point(app: &App, part: SettingsPart) -> (f32, f32) {
    let layout = app.settings_layout();
    let split_action = |target: SettingsPart| {
        layout.plugin_split.as_ref().and_then(|split| {
            split
                .detail_actions
                .iter()
                .find(|(_, candidate)| *candidate == target)
                .map(|&(rect, _)| rect)
        })
    };
    let rect = match part {
        SettingsPart::Close => layout.close,
        SettingsPart::SearchField => layout.search,
        SettingsPart::Page(page) => layout.pages.iter().find(|(p, _)| *p == page).unwrap().1,
        // 取最近一次绘制登记的位置：滚动以后，之前登记的位置可能尚未清除。
        SettingsPart::Reset(s) => {
            let mut links = app.hits.reset_links.iter();
            links.rfind(|(setting, _)| *setting == s).unwrap().1
        }
        SettingsPart::Field(s) | SettingsPart::Switch(s) | SettingsPart::Action(s) => {
            split_action(part).unwrap_or_else(|| {
                let row = layout.row(s).unwrap();
                if matches!(part, SettingsPart::Action(Setting::Plugin(_))) {
                    row.row
                } else {
                    row.control
                }
            })
        }
        SettingsPart::PluginMenu(index) => match layout.row(Setting::PluginHeader(index)) {
            Some(row) => crate::layout::plugin_header_menu_rect(row),
            None => split_action(part).unwrap_or_else(|| {
                crate::layout::plugin_row_menu_rect(layout.row(Setting::Plugin(index)).unwrap())
            }),
        },
        SettingsPart::PluginSearch => {
            crate::layout::plugin_search_rect(layout.row(Setting::InstallPlugin).unwrap())
        }
        SettingsPart::PluginTab(tab) => {
            layout
                .plugin_split
                .as_ref()
                .unwrap()
                .tabs
                .iter()
                .find(|&&(candidate, _)| candidate == tab)
                .unwrap()
                .1
        }
        SettingsPart::PluginSelect(index) => layout.row(Setting::Plugin(index)).unwrap().row,
        SettingsPart::CommunitySelect(index) => {
            layout.row(Setting::CommunityPlugin(index)).unwrap().row
        }
        SettingsPart::CommunityUrl(_)
        | SettingsPart::MarketDetailTab(_)
        | SettingsPart::InstalledDetailTab(_) => split_action(part).unwrap(),
        SettingsPart::PluginBack => layout.plugin_back.unwrap(),
        SettingsPart::PluginDoc(index, kind) => {
            let row = layout.row(Setting::PluginHeader(index)).unwrap();
            let docs = &app.settings.listed.plugin_details_page[index].docs;
            let font = cpui_render::Font::ui(app.fonts.ui);
            let fonts = app.frame.renderer.as_ref().unwrap().font_system();
            let right = app.plugin_doc_right(row);
            let buttons =
                crate::layout::plugin_doc_buttons(row.row, right, docs, |t| fonts.measure(font, t));
            buttons.into_iter().find(|(doc, _)| *doc == kind).unwrap().1
        }
        SettingsPart::PluginUpdate(index) => split_action(part).unwrap_or_else(|| {
            let row = layout.row(Setting::Plugin(index)).unwrap();
            let font = cpui_render::Font::ui(app.fonts.ui);
            let fonts = app.frame.renderer.as_ref().unwrap().font_system();
            app.plugin_update_rect(row, index, |t| fonts.measure(font, t))
                .unwrap()
        }),
        SettingsPart::PluginSearchHit(setting) => layout.row(setting).unwrap().row,
        SettingsPart::Check(s, index) => {
            crate::layout::plugin_check_rect(layout.row(s).unwrap().control, index)
        }
        SettingsPart::CommunityMenu(index) => crate::layout::plugin_menu_rect(
            layout.row(Setting::CommunityPlugin(index)).unwrap().control,
        ),
        SettingsPart::Copy(s) | SettingsPart::Link(s) => {
            app.settings_value_area(&layout, s).unwrap()
        }
        SettingsPart::WincSite => app.settings_tagline_area(&layout).unwrap(),
        SettingsPart::FontMenu(s) | SettingsPart::Browse(s) => {
            crate::layout::font_menu_button(layout.row(s).unwrap().control)
        }
        SettingsPart::Decrease(s) => StepperParts::new(layout.row(s).unwrap().control).minus,
        SettingsPart::Increase(s) => StepperParts::new(layout.row(s).unwrap().control).plus,
        SettingsPart::Theme(choice) => {
            let control = layout.row(Setting::Theme).unwrap().control;
            let i = THEME_CHOICES
                .iter()
                .position(|(c, _)| *c == choice)
                .unwrap();
            crate::layout::theme_segment(control, i)
        }
        SettingsPart::NamedTheme(dark, i) => {
            let setting = if dark {
                Setting::DarkTheme
            } else {
                Setting::LightTheme
            };
            theme_tile(layout.row(setting).unwrap().control, i)
        }
        SettingsPart::AppIcon(icon) => {
            let i = winc_config::AppIcon::ALL
                .iter()
                .position(|&other| other == icon)
                .unwrap();
            icon_tile(layout.row(Setting::AppIcon).unwrap().control, i)
        }
        SettingsPart::KeySearch => app.keys_layout().header.search,
        SettingsPart::Record => app.keys_layout().header.record,
        SettingsPart::Keymap => app.keys_layout().header.value,
        // 取一行左端名称前的空白，右侧的键帽和悬停时的链接不会挡住。
        SettingsPart::KeyRow(id) => {
            let keys = app.keys_layout();
            let row = keys.rows().find(|(_, row)| row.id == id).unwrap().0;
            Rect::new(
                row.x,
                row.y,
                crate::theme::SETTINGS_INSET,
                crate::theme::KEYS_ROW,
            )
        }
        // 按钮、链接和 × 的位置在绘制时才确定，调用前需要先绘制一帧。
        SettingsPart::KeyEdit(_)
        | SettingsPart::KeyReset(_)
        | SettingsPart::KeyVim(..)
        | SettingsPart::KeyRemove(_)
        | SettingsPart::KeySave
        | SettingsPart::KeyCancel => {
            let found = app.hits.keys_parts.iter().find(|(_, p)| *p == part);
            found.expect("先绘制一帧").0
        }
        SettingsPart::RequiredInstall(s) => {
            let row = layout.row(s).unwrap();
            let item = app.settings.listed.plugin_required_row(s).unwrap();
            let font = cpui_render::Font::ui(app.fonts.ui_small);
            let fonts = app.frame.renderer.as_ref().unwrap().font_system();
            let parts =
                crate::layout::RequiredParts::new(row.row, item, |t| fonts.measure(font, t));
            parts.install.unwrap()
        }
        // 链接的位置在绘制时才确定，调用前需要先绘制一帧。
        SettingsPart::Install(id) => {
            let links = &app.hits.install_links;
            links.iter().find(|(l, _)| *l == id).unwrap().1
        }
    };
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

fn click_part(app: &mut App, part: SettingsPart) {
    let point = settings_point(app, part);
    click(app, point);
}

/// 主修饰键（macOS 上是 ⌘，其他系统上是 Ctrl）按下时的修饰键状态：⌘ 单击、⌘ 悬停用。
fn command_modifiers() -> winit::keyboard::ModifiersState {
    if cfg!(target_os = "macos") {
        winit::keyboard::ModifiersState::SUPER
    } else {
        winit::keyboard::ModifiersState::CONTROL
    }
}

/// 测试中的界面文字中回收站的叫法（中文）：macOS 上叫「废纸篓」，其他系统叫「回收站」。
fn trash_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "废纸篓"
    } else {
        "回收站"
    }
}

/// 在 `at` 处双击：第二次按下紧接着第一次，与两次之间过了多久无关。
///
/// 第一次单击可能在当前线程上运行 `git` 等外部程序（测试中后台任务就地执行），负载高时耗时
/// 超过连击的间隔，第二次按下会被当作单击。
#[cfg(unix)]
pub(super) fn double_click(app: &mut App, at: (f32, f32)) {
    click(app, at);
    if let Some(last) = &mut app.pointer.last_click {
        last.at = std::time::Instant::now();
    }
    click(app, at);
}

/// 在 `(x, y)` 处按下并释放左键。
pub(super) fn click(app: &mut App, (x, y): (f32, f32)) {
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_up(MouseButton::Left);
}

/// 将 `image` 写成未压缩的 PNG 文件。
///
/// zlib 流只使用存储块（stored block，每块最多 `0xffff` 字节），无需压缩库；截图文件体积因此较大，
/// 但测试场景可以接受。
fn write_png(path: &Path, image: &Snapshot) -> std::io::Result<()> {
    let (w, h) = (image.width as usize, image.height as usize);
    let mut raw = Vec::with_capacity((w * 4 + 1) * h);

    for row in image.pixels.chunks(w).take(h) {
        // 每行扫描线以滤波类型 0（不滤波）开头。
        raw.push(0);

        for &px in row {
            raw.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8, 0xff]);
        }
    }

    let mut zlib = vec![0x78, 0x01];

    for (i, block) in raw.chunks(0xffff).enumerate() {
        let last = (i + 1) * 0xffff >= raw.len();
        let len = block.len() as u16;
        zlib.push(u8::from(last));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }

    let (mut a, mut b) = (1u32, 0u32);

    for &byte in &raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }

    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut header = Vec::new();
    header.extend_from_slice(&image.width.to_be_bytes());
    header.extend_from_slice(&image.height.to_be_bytes());
    // IHDR 的后五个字节：位深 8、颜色类型 6（RGBA）、压缩方法 0、滤波方法 0、不隔行扫描（0）。
    header.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();

    for (kind, data) in [(b"IHDR", &header), (b"IDAT", &zlib), (b"IEND", &Vec::new())] {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        let crc = crc32(&png[start..]);
        png.extend_from_slice(&crc.to_be_bytes());
    }

    std::fs::write(path, png)
}

/// 返回 `data` 的 CRC-32，用于 PNG 数据块的校验（多项式 `0xEDB88320`，反射形式）。
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;

    for &byte in data {
        crc ^= u32::from(byte);

        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }

    !crc
}

/// 「提交并推送」进行期间切换了目录：提交完成后不推送（否则会推送到当前打开的仓库），
/// 只提示提交发生在哪个仓库。
#[test]
fn a_commit_finishing_after_a_folder_switch_does_not_push_the_new_repo() {
    let dir = sample_folder("commit-elsewhere");
    let mut app = app_with(&dir, false);
    let elsewhere = dir.join("other-repo");
    app.git.commit.busy = true;
    app.committed_in(&elsewhere);
    assert!(app.git.branch.running.is_none());
    assert!(app.git.commit.busy, "这边正在提交的不受影响");
    assert_eq!(
        app.status.message.as_deref(),
        Some("已在「other-repo」中提交 abc1234")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
