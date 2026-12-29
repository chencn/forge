//! 预览：Markdown（后台解析、滚动、链接和图片）、图片和 SVG（后台解码、分栏预览）、表格（后台
//! 读取 xlsx、csv）、PDF（渲染线程逐页渲染）、LaTeX（本机的 TeX 编译出 PDF）。
//!
//! 各种预览都在后台线程完成解码、解析和绘制，界面只收结果；排版与绘制在 `view` 模块中完成。

use std::path::{Path, PathBuf};

use winc_editor::{DocumentId, PreviewKind, PreviewMode};
use winc_i18n::t;

use crate::app::{App, NoticeKind, UserEvent};

pub(crate) mod images;
pub(crate) mod latex;
pub(crate) mod markdown;
pub(crate) mod pdf;
pub(crate) mod tables;

/// 能在浏览器中打开的网页文件的扩展名（小写）。
const PAGE_EXTENSIONS: &[&str] = &["html", "htm", "xhtml"];
/// 找段落的边界时往前、往后各看多少行：很长的一段不再找下去。
const PARAGRAPH_LOOK: usize = 500;

/// 第 `line` 行的文字，不含换行符。
fn line_text(rope: &ropey::Rope, line: usize) -> String {
    winc_core::text::line_slice(rope, line).to_string()
}

impl App {
    /// 文档关闭后释放各窗格为它保留的预览。
    pub(in crate::app) fn forget_previews(&mut self, id: DocumentId) {
        self.preview.latex.forget(id);
        let forget = |markdown: &mut markdown::MarkdownPreview,
                      split: &mut images::SplitPreview,
                      cache: &mut Option<images::PictureCache>| {
            markdown.forget(id);
            if split.doc == Some(id) {
                *split = Default::default();
            }
            if cache.as_ref().is_some_and(|c| c.doc == id) {
                *cache = None;
            }
        };
        let preview = &mut self.preview;
        forget(
            &mut preview.markdown,
            &mut preview.split,
            &mut preview.picture_cache,
        );
        for pane in self.parked_previews_mut() {
            forget(&mut pane.markdown, &mut pane.split, &mut pane.picture_cache);
        }
    }

    /// 分栏时预览所在的位置（`markdown.splitPreviewPosition`），没有设置时在右侧。
    pub(crate) fn split_position(&self) -> winc_config::SplitPosition {
        self.config.split_preview_position.unwrap_or_default()
    }

    /// 当前标签是否在编辑 `kind` 类文件的源代码：可以修改，显示着源代码（纯源码或分栏）。
    pub(crate) fn writes_source(&self, kind: PreviewKind) -> bool {
        self.editor.active().is_some_and(|d| {
            d.preview_kind() == Some(kind)
                && d.edits_text()
                && d.readonly_reason().is_none()
                && d.preview_mode() != PreviewMode::Preview
        })
    }

    /// 当前标签是本机磁盘上的网页文件时返回它的路径（标签栏右端显示「在浏览器中打开」）。
    ///
    /// 远端主机上的文件没有本机浏览器可以打开的地址。
    pub(crate) fn browser_page(&self) -> Option<&Path> {
        let doc = self.editor.active()?;
        if doc.unsupported.is_some() || doc.title.is_some() {
            return None;
        }
        let path = doc
            .path
            .as_deref()
            .filter(|p| !winc_backend::is_remote(p))?;
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        PAGE_EXTENSIONS
            .contains(&extension.as_str())
            .then_some(path)
    }

    /// 用默认浏览器打开当前的网页文件。
    ///
    /// 查询和启动浏览器在后台线程进行，没有事件循环时（测试中）在本线程进行。浏览器读的是
    /// 磁盘上的文件：启动后有未保存的修改时在状态栏提示。
    pub(in crate::app) fn open_in_browser(&mut self) {
        let Some(path) = self.browser_page().map(Path::to_path_buf) else {
            return;
        };
        let dirty = self.editor.active().is_some_and(|d| d.is_dirty());
        let Some(proxy) = self.link.proxy.clone() else {
            let result = crate::system::open_in_browser(&path);
            self.browser_opened(result, dirty);
            return;
        };
        winc_editor::background::spawn_blocking(move || {
            let result = crate::system::open_in_browser(&path);
            let _ = proxy.send_event(UserEvent::BrowserOpened(result, dirty));
        });
    }

    /// 在界面线程显示浏览器启动失败或网页有未保存修改的提示。
    pub(in crate::app) fn browser_opened(&mut self, result: std::io::Result<()>, dirty: bool) {
        match result {
            Ok(()) if dirty => self.flash(t!("preview-browser-unsaved")),
            Ok(()) => {}
            Err(e) => self.notify(
                NoticeKind::Error,
                t!("preview-browser-failed", error = e.to_string()),
            ),
        }
    }
}

/// 各类预览的状态：图片、表格、分栏、Markdown 与 PDF。
pub(crate) struct PreviewState {
    /// 图片预览缩放后的图片缓存。
    pub(crate) picture_cache: Option<images::PictureCache>,
    /// 当前图片预览的缩放倍数与滚动位置。
    pub(crate) picture_view: images::PictureView,
    /// 后台的图片解码和 SVG 绘制任务。
    pub(in crate::app) images: images::ImageJobs,
    /// 后台的表格读取任务。
    pub(in crate::app) tables: tables::TableJobs,
    /// 表格预览上次绘制的几何：工作表标签、最大滚动距离和列宽缓存。
    pub(crate) table_layout: tables::TableLayout,
    /// 表格中的查找结果，供查找条使用。
    pub(crate) table_search: tables::TableSearch,
    /// 分栏中的图片预览。
    pub(crate) split: images::SplitPreview,
    /// Markdown 预览（分栏或仅预览模式）。
    pub(crate) markdown: markdown::MarkdownPreview,
    /// 当前标签的 PDF 预览。
    pub(crate) pdf: pdf::PdfPreview,
    /// LaTeX 文档的编译，各窗格共用。
    pub(crate) latex: latex::LatexBuilds,
    /// 插件页面标签的布局缓存。
    pub(crate) pages: crate::plugin_page::PageLayouts,
    /// 分栏预览时在前的一边（左边或上边）占分栏前宽度或高度的比例，取值 0 到 1，`None` 表示
    /// 各占一半。
    ///
    /// 拖动中间的分隔线时改变，所有分栏预览的标签共用该值。
    pub(in crate::app) split_share: Option<f32>,
}

/// 随窗格走的预览状态：拆分后每个窗格各有一份，见 [`PreviewState::exchange`]。
#[derive(Default)]
pub(crate) struct PanePreview {
    picture_cache: Option<images::PictureCache>,
    picture_view: images::PictureView,
    table_layout: tables::TableLayout,
    split: images::SplitPreview,
    markdown: markdown::MarkdownPreview,
    pdf: pdf::PdfPreview,
}

impl std::fmt::Debug for PanePreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PanePreview")
    }
}

impl PanePreview {
    /// 这个窗格正在预览的 PDF 文件和它此刻的阅读位置。
    pub(crate) fn pdf_place(&self) -> Option<(&PathBuf, &pdf::Place)> {
        self.pdf.current_place()
    }

    /// 该窗格是否存在可释放的预览位图缓存。
    pub(crate) fn has_reclaimable_bitmaps(&self) -> bool {
        self.picture_cache.is_some()
            || self.markdown.has_reclaimable_bitmaps()
            || self.pdf.has_reclaimable_bitmaps()
    }

    /// 释放该窗格可重建的预览位图缓存，保留排版与滚动位置。
    pub(crate) fn release_bitmaps(&mut self) {
        self.picture_cache = None;
        self.markdown.release_bitmaps();
        self.pdf.release_bitmaps();
    }

    /// 丢掉标题列表量过的宽度，换字体后调用。
    pub(crate) fn forget_title_widths(&mut self) {
        self.markdown.toc_titles = None;
    }
}

impl PreviewState {
    /// 当前窗格是否存在可释放的预览位图缓存。
    pub(crate) fn has_reclaimable_bitmaps(&self) -> bool {
        self.picture_cache.is_some()
            || self.markdown.has_reclaimable_bitmaps()
            || self.pdf.has_reclaimable_bitmaps()
    }

    /// 释放当前窗格可重建的预览位图缓存，保留排版与滚动位置。
    pub(crate) fn release_bitmaps(&mut self) {
        self.picture_cache = None;
        self.markdown.release_bitmaps();
        self.pdf.release_bitmaps();
    }

    /// 和 `other` 交换随窗格走的预览状态；PDF 和书的阅读位置不随窗格走。
    pub(crate) fn exchange(&mut self, other: &mut PanePreview) {
        std::mem::swap(&mut self.picture_cache, &mut other.picture_cache);
        std::mem::swap(&mut self.picture_view, &mut other.picture_view);
        std::mem::swap(&mut self.table_layout, &mut other.table_layout);
        std::mem::swap(&mut self.split, &mut other.split);
        std::mem::swap(&mut self.markdown, &mut other.markdown);
        std::mem::swap(&mut self.pdf, &mut other.pdf);
        self.markdown.trade_places(&mut other.markdown);
        self.pdf.trade_places(&mut other.pdf);
    }
}
