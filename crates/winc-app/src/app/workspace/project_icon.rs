//! 工作区项目图标：打开目录的 `.winc/icon.svg`、`.winc/icon.png` 等图片文件显示在侧栏顶部的项目
//! 徽章中。
//!
//! 图标在后台读取和解码，界面线程只绘制缓存的像素。没有图标、文件过大或无法解码时继续使用原有
//! 的首字母徽章，不影响现有的项目。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use winc_i18n::t;
use winc_preview::image::{self, Picture, Pixels};
use winc_preview::svg;

use super::*;
use crate::app::preview::images::system_glyphs;

/// 项目图标在 `.winc` 目录下的候选文件名，按优先级排列。
const ICON_FILES: &[&str] = &[
    "icon.svg",
    "icon.png",
    "icon.webp",
    "icon.jpg",
    "icon.jpeg",
    "icon.gif",
    "icon.bmp",
    "icon.ico",
];

/// 系统文件对话框可以选择的项目图标扩展名，与 [`ICON_FILES`] 对应。
pub(in crate::app) const ICON_EXTENSIONS: &[&str] =
    &["svg", "png", "webp", "jpg", "jpeg", "gif", "bmp", "ico"];

/// 内置可选的项目图标（直接复用 `cpui-icons`，8×6 共 48 个常用项目徽章图标）。
pub(crate) const BUILTIN_PROJECT_ICONS: &[cpui_icons::IconName] = &[
    cpui_icons::IconName::Rocket,
    cpui_icons::IconName::Code,
    cpui_icons::IconName::Terminal,
    cpui_icons::IconName::Database,
    cpui_icons::IconName::Server,
    cpui_icons::IconName::Globe,
    cpui_icons::IconName::Cloud,
    cpui_icons::IconName::Cpu,
    cpui_icons::IconName::Layers,
    cpui_icons::IconName::Cube,
    cpui_icons::IconName::Package,
    cpui_icons::IconName::Containers,
    cpui_icons::IconName::GitBranch,
    cpui_icons::IconName::GitMerge,
    cpui_icons::IconName::Plug,
    cpui_icons::IconName::Modules,
    cpui_icons::IconName::Bug,
    cpui_icons::IconName::Flask,
    cpui_icons::IconName::Wrench,
    cpui_icons::IconName::Hammer,
    cpui_icons::IconName::Gear,
    cpui_icons::IconName::Shield,
    cpui_icons::IconName::ShieldCheck,
    cpui_icons::IconName::Key,
    cpui_icons::IconName::Laptop,
    cpui_icons::IconName::Smartphone,
    cpui_icons::IconName::Monitor,
    cpui_icons::IconName::HardDrive,
    cpui_icons::IconName::Wifi,
    cpui_icons::IconName::Camera,
    cpui_icons::IconName::Headphones,
    cpui_icons::IconName::Music,
    cpui_icons::IconName::Palette,
    cpui_icons::IconName::Brush,
    cpui_icons::IconName::PenTool,
    cpui_icons::IconName::Building,
    cpui_icons::IconName::Home,
    cpui_icons::IconName::Map,
    cpui_icons::IconName::Compass,
    cpui_icons::IconName::Flag,
    cpui_icons::IconName::Flame,
    cpui_icons::IconName::Zap,
    cpui_icons::IconName::Star,
    cpui_icons::IconName::Heart,
    cpui_icons::IconName::Sparkle,
    cpui_icons::IconName::Lightbulb,
    cpui_icons::IconName::Leaf,
    cpui_icons::IconName::Coffee,
];

/// 把 `cpui-icons` 图标与徽章前景/背景色合成为 `.winc/icon.svg` 原文。
pub(crate) fn builtin_icon_svg(
    icon: cpui_icons::IconName,
    background: cpui_render::Color,
    foreground: cpui_render::Color,
) -> String {
    let mut raw = String::new();
    let _ = icon.write_svg(&mut raw);
    let inner = raw
        .find('>')
        .and_then(|start| raw.strip_suffix("</svg>").map(|s| &s[start + 1..]))
        .unwrap_or("");
    let hex = |c: cpui_render::Color| {
        let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", ch(c.r), ch(c.g), ch(c.b))
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32"><rect width="32" height="32" fill="{}"/><g transform="translate(6 6) scale(0.833333)" fill="none" stroke="{}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</g></svg>"#,
        hex(background),
        hex(foreground),
        inner,
    )
}

/// 项目图标文件的最大字节数（1 MiB）；超过时忽略，避免解析仓库中的超大文件。
const ICON_MAX_BYTES: u64 = 1 << 20;

/// 后台读取的结果：目录、请求票据和解码好的图片；`picture` 为 `None` 表示没有图标或解码失败。
struct IconRead {
    root: PathBuf,
    ticket: Arc<()>,
    picture: Option<Picture>,
}

/// 项目图标的状态：当前目录、正在显示的图标、正在进行的后台读取和结果通道。
pub(crate) struct ProjectIconState {
    /// 最近一次请求图标时已经确认的目录；目录未变时不重复读取。
    root: Option<PathBuf>,
    /// 当前显示的图标；没有图标或尚未读好时为 `None`。
    icon: Option<Rc<ProjectIcon>>,
    /// 正在进行的后台读取：目录和票据；结果回来时据此丢弃旧请求的结果。
    loading: Option<(PathBuf, Arc<()>)>,
    /// 后台读取结果的通道：发送端交给工作线程，接收端由界面线程轮询。
    results: (mpsc::Sender<IconRead>, mpsc::Receiver<IconRead>),
}

impl Default for ProjectIconState {
    fn default() -> Self {
        Self {
            root: None,
            icon: None,
            loading: None,
            results: mpsc::channel(),
        }
    }
}

/// 解码后缓存像素的项目图标。
#[allow(dead_code, reason = "项目徽章像素渲染保留，IDEA 侧栏当前不绘制徽章")]
pub(crate) struct ProjectIcon {
    picture: Picture,
    /// 最近一次渲染的物理像素边长和像素。
    pixels: RefCell<Option<(u32, Rc<Pixels>)>>,
}

impl ProjectIcon {
    fn new(picture: Picture) -> Self {
        Self {
            picture,
            pixels: RefCell::new(None),
        }
    }

    /// 返回项目徽章大小 `size`（物理像素）的方形像素：
    ///
    /// 图片按比例缩放到方形中并居中，四角按徽章的圆角裁切（20 逻辑像素的徽章圆角为 6）。
    #[allow(dead_code, reason = "项目徽章像素渲染保留，IDEA 侧栏当前不绘制徽章")]
    pub(crate) fn pixels(&self, size: u32) -> Rc<Pixels> {
        let cached = self
            .pixels
            .borrow()
            .as_ref()
            .filter(|(cached, _)| *cached == size)
            .map(|(_, pixels)| Rc::clone(pixels));
        if let Some(pixels) = cached {
            return pixels;
        }
        let pixels = Rc::new(render_badge(&self.picture, size));
        *self.pixels.borrow_mut() = Some((size, Rc::clone(&pixels)));
        pixels
    }
}

/// 读取并解码 `path` 处的一张图标图片。
fn load_picture(path: &Path) -> Result<Picture, String> {
    let metadata = winc_backend::fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err(t!("preview-image-not-regular-file").to_owned());
    }
    if metadata.len == 0 || metadata.len > ICON_MAX_BYTES {
        return Err(t!("preview-image-too-large").to_owned());
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        let text = winc_backend::fs::read_to_string(path).map_err(|error| error.to_string())?;
        svg::load(&text, path.parent(), Some(system_glyphs()))
    } else {
        image::load(path)
    }
}

/// 读取并解码目录 `root` 下的项目图标：按 [`ICON_FILES`] 的顺序返回第一个可以解码的文件。
///
/// 读取、解码失败或文件为空时跳过该候选；没有图标时返回 `None`。
fn load_icon(root: &Path) -> Option<Picture> {
    let dir = root.join(".winc");
    ICON_FILES
        .iter()
        .find_map(|name| load_picture(&dir.join(name)).ok())
}

/// 移除目录 `root` 下 `.winc/icon.*` 候选文件，保留名为 `keep` 的那一个（如有）。
fn remove_project_icons(root: &Path, keep: Option<&str>) -> Result<(), String> {
    let dir = root.join(".winc");
    for candidate in ICON_FILES {
        if keep == Some(*candidate) {
            continue;
        }
        let path = dir.join(candidate);
        if let Err(error) = winc_backend::fs::remove_file(&path)
            && !winc_backend::fs::is_absent(&error)
        {
            return Err(error.to_string());
        }
    }
    Ok(())
}

/// 把 `bytes` 保存为目录 `root` 下的 `.winc/<name>`，写好之后才移除其他格式的旧图标。
fn save_project_icon(root: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let options = winc_backend::fs::SaveOptions {
        in_memory: true,
        ..Default::default()
    };
    winc_backend::fs::save(root.join(".winc").join(name), &options, |out| {
        out.write_all(bytes)
    })
    .map_err(|error| error.to_string())?;
    remove_project_icons(root, Some(name))
}

/// 把 `source` 作为项目 `root` 的图标保存到 `.winc/icon.<扩展名>`，并移除其他格式的旧图标。
fn write_project_icon(root: &Path, source: &Path) -> Result<(), String> {
    let ext = source
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|ext| ICON_EXTENSIONS.contains(&ext.as_str()))
        .ok_or_else(|| t!("preview-image-format-unsupported").to_owned())?;
    load_picture(source)
        .map(|_| ())
        .map_err(|error| t!("preview-image-decode-failed", error = error))?;
    let bytes = winc_backend::fs::read(source).map_err(|error| error.to_string())?;
    save_project_icon(root, &format!("icon.{ext}"), &bytes)
}

/// 把 `picture` 渲染为方形 `size`×`size` 的像素，按比例居中放入并裁出圆角。
#[allow(dead_code, reason = "项目徽章像素渲染保留，IDEA 侧栏当前不绘制徽章")]
fn render_badge(picture: &Picture, size: u32) -> Pixels {
    let size = size.max(1);
    let (src_w, src_h) = (picture.width.max(1), picture.height.max(1));
    let scale = (size as f32 / src_w as f32).min(size as f32 / src_h as f32);
    let width = ((src_w as f32 * scale).round() as u32).clamp(1, size);
    let height = ((src_h as f32 * scale).round() as u32).clamp(1, size);
    let rendered = picture.render(width, height);

    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let left = (size - width) / 2;
    let top = (size - height) / 2;
    let row = (width * 4) as usize;
    for y in 0..height.min(rendered.height) {
        let source = (y * rendered.width * 4) as usize;
        let Some(source) = rendered.rgba.get(source..source + row) else {
            break;
        };
        let target = ((top + y) * size + left) as usize * 4;
        rgba[target..target + row].copy_from_slice(source);
    }
    round_corners(&mut rgba, size);
    Pixels {
        width: size,
        height: size,
        rgba,
    }
}

/// 按项目徽章的比例（20 逻辑像素宽、6 逻辑像素圆角）把方形像素的四角裁成圆角。
#[allow(dead_code, reason = "项目徽章像素渲染保留，IDEA 侧栏当前不绘制徽章")]
fn round_corners(rgba: &mut [u8], size: u32) {
    let half = size as f32 / 2.0;
    let radius = size as f32 * 6.0 / 20.0;
    let inner = (half - radius).max(0.0);
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5 - half;
            let py = y as f32 + 0.5 - half;
            let qx = px.abs() - inner;
            let qy = py.abs() - inner;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
            let coverage = (0.5 - dist).clamp(0.0, 1.0);
            if coverage < 1.0 {
                let alpha = &mut rgba[((y * size + x) * 4 + 3) as usize];
                *alpha = (f32::from(*alpha) * coverage).round() as u8;
            }
        }
    }
}

/// 返回 `path` 是否为目录 `root` 的项目图标候选文件之一。
pub(in crate::app) fn is_icon_path(root: &Path, path: &Path) -> bool {
    let dir = root.join(".winc");
    if path.parent() != Some(dir.as_path()) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    ICON_FILES
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

impl App {
    /// 返回当前打开目录的项目图标；没有图标或尚未读好时为 `None`。
    pub(crate) fn project_icon(&self) -> Option<&ProjectIcon> {
        self.disk.project_icon.icon.as_deref()
    }

    /// 当前打开的目录变化后，为新目录读取项目图标；目录未变时不重复读取。
    pub(in crate::app) fn refresh_project_icon(&mut self) {
        let root = self.editor.root().map(Path::to_path_buf);
        if self.disk.project_icon.root == root {
            return;
        }
        self.reload_project_icon();
    }

    /// 清除当前项目图标，并为打开的目录重新读取一次（例如目录切换或图标文件变化）。
    pub(in crate::app) fn reload_project_icon(&mut self) {
        let root = self.editor.root().map(Path::to_path_buf);
        let state = &mut self.disk.project_icon;
        state.root = root.clone();
        state.icon = None;
        state.loading = None;
        let Some(root) = root else {
            self.request_redraw();
            return;
        };
        let ticket = Arc::new(());
        state.loading = Some((root.clone(), Arc::clone(&ticket)));
        let sender = state.results.0.clone();
        // 本机目录和远端目录都由后台线程读取；解码过的图标只保留在界面线程。
        self.spawn_blocking_then(UserEvent::ProjectIconRead, move || {
            let picture = load_icon(&root);
            let _ = sender.send(IconRead {
                root,
                ticket,
                picture,
            });
        });
        self.request_redraw();
    }

    /// 收取后台读好的项目图标；目录已经切换或又发起了新的读取时丢弃旧结果。
    pub(in crate::app) fn poll_project_icon(&mut self) {
        while let Ok(read) = self.disk.project_icon.results.1.try_recv() {
            let current = self
                .disk
                .project_icon
                .loading
                .as_ref()
                .is_some_and(|(root, ticket)| {
                    root == &read.root && Arc::ptr_eq(ticket, &read.ticket)
                });
            if !current {
                continue;
            }
            self.disk.project_icon.loading = None;
            self.disk.project_icon.icon = read
                .picture
                .map(|picture| Rc::new(ProjectIcon::new(picture)));
            self.request_redraw();
        }
    }
    /// 在后台执行项目图标文件更新，完成后通过 [`UserEvent::ProjectIconSaved`] 回到界面线程。
    fn run_project_icon_task(
        &mut self,
        task: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
    ) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let Some(proxy) = self.link.proxy.clone() else {
            let result = winc_backend::remote::allow_blocking(|| task(root));
            self.project_icon_saved(result);
            return;
        };
        winc_editor::background::spawn_blocking(move || {
            let result = task(root);
            let _ = proxy.send_event(UserEvent::ProjectIconSaved(result));
        });
    }

    /// 把用户在系统文件对话框中选中的 `source` 作为当前项目的图标：在后台复制为
    /// `.winc/icon.<扩展名>`，成功后重新读取图标。
    pub(in crate::app) fn set_project_icon(&mut self, source: &Path) {
        let source = source.to_path_buf();
        self.run_project_icon_task(move |root| write_project_icon(&root, &source));
    }
}

/// 项目图标选择对话框的状态：当前选中的内置图标下标和徽章色板下标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectIconDialog {
    pub(crate) icon: usize,
    pub(crate) color: usize,
}

/// 项目图标选择对话框中各个交互元素的命中矩形。
pub(crate) struct ProjectIconLayout {
    pub(crate) panel: Rect,
    pub(crate) close: Rect,
    pub(crate) preview: Rect,
    pub(crate) colors: [Rect; winc_config::BADGE_COLORS],
    pub(crate) grid_box: Rect,
    pub(crate) icons: Vec<Rect>,
    pub(crate) choose_file: Rect,
    pub(crate) cancel: Rect,
    pub(crate) apply: Rect,
}

const GRID_COLS: usize = 8;
const GRID_ROWS: usize = 6;

impl ProjectIconLayout {
    pub(crate) fn compute(window: Rect) -> Self {
        let pad = 14.0;
        let grid_pad = 6.0;
        let cell_w = 34.0;
        let cell_h = 30.0;
        let gap = 4.0;
        let inner_grid_w = GRID_COLS as f32 * cell_w + (GRID_COLS - 1) as f32 * gap;
        let inner_grid_h = GRID_ROWS as f32 * cell_h + (GRID_ROWS - 1) as f32 * gap;
        let grid_box_w = inner_grid_w + grid_pad * 2.0;
        let grid_box_h = inner_grid_h + grid_pad * 2.0;
        let w = grid_box_w + pad * 2.0;
        let header_h = 20.0;
        let preview_h = 32.0;
        let footer_h = 26.0;
        let h = pad + header_h + 10.0 + preview_h + 10.0 + grid_box_h + 12.0 + footer_h + pad;
        let x = ((window.w - w) / 2.0).max(16.0).round();
        let y = ((window.h - h) / 2.0).max(24.0).round();
        let panel = Rect::new(x, y, w, h);

        let close = Rect::new(panel.right() - pad - 20.0, y + pad, 20.0, 20.0);
        let preview_y = y + pad + header_h + 10.0;
        let preview = Rect::new(x + pad, preview_y, preview_h, preview_h);

        let swatch = 16.0;
        let swatches_x = preview.right() + 14.0;
        let swatches_span = (panel.right() - pad - swatches_x - swatch).max(0.0);
        let swatch_step = if winc_config::BADGE_COLORS > 1 {
            swatches_span / (winc_config::BADGE_COLORS - 1) as f32
        } else {
            0.0
        };
        let swatch_y = preview_y + (preview_h - swatch) / 2.0;
        let colors = std::array::from_fn(|i| {
            Rect::new(
                (swatches_x + i as f32 * swatch_step).round(),
                swatch_y,
                swatch,
                swatch,
            )
        });

        let grid_box = Rect::new(
            x + pad,
            preview_y + preview_h + 10.0,
            grid_box_w,
            grid_box_h,
        );
        let mut icons = Vec::with_capacity(BUILTIN_PROJECT_ICONS.len());
        for i in 0..BUILTIN_PROJECT_ICONS.len() {
            let col = i % GRID_COLS;
            let row = i / GRID_COLS;
            icons.push(Rect::new(
                grid_box.x + grid_pad + col as f32 * (cell_w + gap),
                grid_box.y + grid_pad + row as f32 * (cell_h + gap),
                cell_w,
                cell_h,
            ));
        }

        let footer_y = grid_box.bottom() + 12.0;
        let choose_file = Rect::new(x + pad, footer_y, 104.0, footer_h);
        let btn_w = 58.0;
        let apply = Rect::new(panel.right() - pad - btn_w, footer_y, btn_w, footer_h);
        let cancel = Rect::new(apply.x - 6.0 - btn_w, footer_y, btn_w, footer_h);

        Self {
            panel,
            close,
            preview,
            colors,
            grid_box,
            icons,
            choose_file,
            cancel,
            apply,
        }
    }
}

impl App {
    /// 返回当前项目的徽章色板下标。
    fn project_badge_color_index(&self) -> usize {
        let color = match self.git.main_worktree() {
            Some(main) => self.state.badge_color(&main.path),
            None => self
                .editor
                .root()
                .map_or(0, |root| self.state.badge_color(root)),
        };
        color % winc_config::BADGE_COLORS
    }

    /// 打开项目图标选择对话框：支持选色 + 48 个内置 `cpui-icons` 网格，以及「选择图片…」。
    pub(in crate::app) fn open_project_icon_picker(&mut self) {
        if self.editor.root().is_none() {
            return;
        }
        self.overlays.project_icon_dialog = Some(ProjectIconDialog {
            icon: 0,
            color: self.project_badge_color_index(),
        });
        self.set_hover(Hover::None);
        self.request_redraw();
    }

    /// 关闭项目图标选择对话框。
    pub(in crate::app) fn close_project_icon_dialog(&mut self) {
        if self.overlays.project_icon_dialog.take().is_some() {
            self.request_redraw();
        }
    }

    /// 应用当前项目图标对话框中选中的内置图标与配色，写入 `.winc/icon.svg`。
    fn apply_project_icon_dialog(&mut self) {
        let Some(dialog) = self.overlays.project_icon_dialog.take() else {
            return;
        };
        let Some(&icon) = BUILTIN_PROJECT_ICONS.get(dialog.icon) else {
            return;
        };
        let (bg, fg) = self.palette.badges[dialog.color % winc_config::BADGE_COLORS];
        let svg = builtin_icon_svg(icon, bg, fg);
        self.run_project_icon_task(move |root| {
            save_project_icon(&root, "icon.svg", svg.as_bytes())
        });
        self.request_redraw();
    }

    /// 处理项目图标选择对话框上的鼠标左键点击。
    pub(in crate::app) fn press_project_icon_dialog(&mut self, x: f32, y: f32, double: bool) {
        let layout = ProjectIconLayout::compute(self.layout.window);
        if !layout.panel.contains(x, y)
            || layout.close.contains(x, y)
            || layout.cancel.contains(x, y)
        {
            self.close_project_icon_dialog();
            return;
        }
        if layout.choose_file.contains(x, y) {
            self.close_project_icon_dialog();
            self.pick(Pick::ProjectIcon);
            return;
        }
        if layout.apply.contains(x, y) {
            self.apply_project_icon_dialog();
            return;
        }
        if let Some(color) = layout.colors.iter().position(|r| r.contains(x, y)) {
            if let Some(dialog) = &mut self.overlays.project_icon_dialog {
                dialog.color = color;
            }
            self.request_redraw();
            return;
        }
        if let Some(icon) = layout.icons.iter().position(|r| r.contains(x, y)) {
            if let Some(dialog) = &mut self.overlays.project_icon_dialog {
                dialog.icon = icon;
            }
            if double {
                self.apply_project_icon_dialog();
            } else {
                self.request_redraw();
            }
        }
    }

    /// 鼠标是否悬停在项目图标对话框的可点击控件上。
    pub(in crate::app) fn project_icon_dialog_hover(&self, x: f32, y: f32) -> bool {
        let layout = ProjectIconLayout::compute(self.layout.window);
        layout.close.contains(x, y)
            || layout.choose_file.contains(x, y)
            || layout.cancel.contains(x, y)
            || layout.apply.contains(x, y)
            || layout.colors.iter().any(|r| r.contains(x, y))
            || layout.icons.iter().any(|r| r.contains(x, y))
    }

    /// 处理项目图标对话框打开期间的键盘导航与确认/取消。
    pub(in crate::app) fn project_icon_dialog_key(&mut self, key: &winit::keyboard::Key) {
        use winit::keyboard::{Key, NamedKey};
        let Some(dialog) = &mut self.overlays.project_icon_dialog else {
            return;
        };
        let count = BUILTIN_PROJECT_ICONS.len();
        match key {
            Key::Named(NamedKey::Escape) => self.close_project_icon_dialog(),
            Key::Named(NamedKey::Enter) => self.apply_project_icon_dialog(),
            Key::Named(NamedKey::ArrowLeft) => {
                dialog.icon = dialog.icon.saturating_sub(1);
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowRight) => {
                dialog.icon = (dialog.icon + 1).min(count - 1);
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowUp) => {
                dialog.icon = dialog.icon.saturating_sub(GRID_COLS);
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowDown) => {
                dialog.icon = (dialog.icon + GRID_COLS).min(count - 1);
                self.request_redraw();
            }
            _ => {}
        }
    }

    /// 移除当前项目 `.winc/icon.*` 图标并恢复默认首字母徽章。
    pub(in crate::app) fn reset_project_icon(&mut self) {
        self.run_project_icon_task(|root| remove_project_icons(&root, None));
    }

    /// 后台保存项目图标的结果：成功时重新读取图标，失败时说明原因。
    pub(in crate::app) fn project_icon_saved(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.reload_project_icon(),
            Err(error) => {
                self.notify(
                    NoticeKind::Error,
                    t!("workspace-project-icon-change-failed", error = error),
                );
                self.request_redraw();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_icon_prefers_svg_and_renders_rounded_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let winc = dir.path().join(".winc");
        std::fs::create_dir_all(&winc).unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="#9E4BFF"/></svg>"##;
        std::fs::write(winc.join("icon.svg"), svg).unwrap();
        std::fs::write(winc.join("icon.png"), [0u8; 8]).unwrap();

        let picture = load_icon(dir.path()).expect("SVG icon should load");
        assert_eq!(picture.format, "SVG");
        let icon = ProjectIcon::new(picture);
        let pixels = icon.pixels(40);
        assert_eq!((pixels.width, pixels.height), (40, 40));
        // 中心不透明，圆角最外沿透明；再次请求同样大小复用缓存。
        let center = ((20 * 40 + 20) * 4) as usize;
        assert_eq!(pixels.rgba[center + 3], 255);
        assert_eq!(pixels.rgba[3], 0);
        assert!(Rc::ptr_eq(&pixels, &icon.pixels(40)));

        assert!(is_icon_path(dir.path(), &winc.join("icon.svg")));
        assert!(!is_icon_path(dir.path(), &winc.join("other.png")));

        // 从文件对话框选择的图片保存为 `.winc/icon.<扩展名>`，并移除其他格式的旧图标。
        let picked = dir.path().join("picked.svg");
        std::fs::write(&picked, svg).unwrap();
        write_project_icon(dir.path(), &picked).unwrap();
        assert!(winc.join("icon.svg").exists());
        assert!(!winc.join("icon.png").exists());

        let unsupported = dir.path().join("picked.txt");
        std::fs::write(&unsupported, "not an image").unwrap();
        assert!(write_project_icon(dir.path(), &unsupported).is_err());
        assert!(!winc.join("icon.txt").exists());

        remove_project_icons(dir.path(), None).unwrap();
        assert!(!winc.join("icon.svg").exists());
        assert!(load_icon(dir.path()).is_none());
    }

    #[test]
    fn missing_or_invalid_project_icon_falls_back_to_none() {
        let dir = tempfile::tempdir().unwrap();
        let winc = dir.path().join(".winc");
        std::fs::create_dir_all(&winc).unwrap();
        assert!(load_icon(dir.path()).is_none());

        std::fs::write(winc.join("icon.svg"), "<not-svg").unwrap();
        assert!(load_icon(dir.path()).is_none());

        std::fs::write(winc.join("icon.png"), [0u8; 8]).unwrap();
        assert!(load_icon(dir.path()).is_none());

        let svg = builtin_icon_svg(
            cpui_icons::IconName::Rocket,
            cpui_render::Color::hex(0x1769FC),
            cpui_render::Color::hex(0xFFFFFF),
        );
        std::fs::write(winc.join("icon.svg"), &svg).unwrap();
        let picture = load_icon(dir.path()).expect("built-in cpui-icons SVG should decode");
        assert_eq!(picture.format, "SVG");
    }
}
