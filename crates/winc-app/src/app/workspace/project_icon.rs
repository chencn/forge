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
    let dir = root.join(".winc");
    winc_backend::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let target = format!("icon.{ext}");
    remove_project_icons(root, Some(&target))?;
    winc_backend::fs::write(dir.join(&target), bytes).map_err(|error| error.to_string())?;
    Ok(())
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

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#000"/></svg>"##;
        std::fs::write(winc.join("icon.svg"), svg).unwrap();
        let picture = load_icon(dir.path()).expect("valid SVG should be used");
        assert_eq!(picture.format, "SVG");
    }
}
