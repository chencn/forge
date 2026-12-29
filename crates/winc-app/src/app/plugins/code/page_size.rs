//! 插件页面内容一栏的尺寸：随 `winc/pageOpened` 和 `winc/pageMoved` 发出，显示着的页面尺寸
//! 变化时发出 `winc/pageResized`。

use super::*;
use crate::plugin_page::{page_column, page_pad};

/// 尺寸持续变化时两次 `winc/pageResized` 之间的最短间隔（100 毫秒）。
const RESIZE_GAP: Duration = Duration::from_millis(100);

/// 最近告诉进程的页面尺寸。
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::app::plugins) struct SentSize {
    /// 宽和高（逻辑像素），尚未告诉或告诉的是 `null` 时为 `None`。
    size: Option<[f32; 2]>,
    /// 最近一次发出 `winc/pageResized` 的时刻。
    at: Option<Instant>,
}

impl SentSize {
    /// 参数中的 `width` 与 `height`，没有尺寸时都为 `null`。
    pub(super) fn fields(self) -> [(&'static str, Json); 2] {
        let value =
            |at: usize| (self.size).map_or(Json::Null, |size| Json::Number(f64::from(size[at])));
        [("width", value(0)), ("height", value(1))]
    }
}

impl App {
    /// 页面 `doc` 正在显示时节点树排版所在一栏的宽和高（逻辑像素），没有显示时为 `None`。
    /// 收缩栏正在展开时取展开后的高度。
    fn page_content_size(&self, doc: DocumentId) -> Option<[f32; 2]> {
        let page = self.plugin_page(doc)?;
        let area = if page.section {
            self.section_page_settled(doc)?
        } else {
            self.page_area(doc)
        };
        if !(page.section || self.page_visible(doc)) || area.w <= 0.0 || area.h <= 0.0 {
            return None;
        }
        let wide = matches!(&page.state, PageState::Ready(tree) if tree.wide);
        let (_, width) = page_column(area, wide, page.panel);
        let (pad_top, pad_bottom) = page_pad(page);
        Some([width, (area.h - pad_top - pad_bottom).max(0.0)])
    }

    /// 记下页面 `doc` 现在的尺寸，随后发出的 `winc/pageOpened` 或 `winc/pageMoved` 带上它。
    pub(in crate::app::plugins) fn note_page_size(&mut self, doc: DocumentId) {
        let size = self.page_content_size(doc);
        if let Some(page) = self.plugin_page_mut(doc) {
            page.size.size = size;
        }
    }

    /// 显示着的页面尺寸与最近告诉进程的不同时发出 `winc/pageResized`，同一页面两次之间至少
    /// 相隔 [`RESIZE_GAP`]。尚未发出 `winc/pageOpened` 的页面只记下尺寸。返回下一次需要检查的
    /// 时刻。
    pub(super) fn page_size_tick(&mut self, now: Instant) -> Option<Instant> {
        self.plugins.as_ref()?.pages.iter().next()?;
        let mut sizes: Vec<(DocumentId, [f32; 2])> = self
            .shown_docked_pages()
            .into_iter()
            .chain(self.editor.active().map(|doc| doc.id))
            .chain(self.preview_page())
            .filter_map(|doc| self.page_content_size(doc).map(|size| (doc, size)))
            .collect();
        for pane in self.background_panes() {
            let found = self.with_pane(pane, |app| {
                (app.editor.active().map(|doc| doc.id))
                    .into_iter()
                    .chain(app.preview_page())
                    .filter_map(|doc| app.page_content_size(doc).map(|size| (doc, size)))
                    .collect::<Vec<_>>()
            });
            // 同一页面显示在几个窗格中时只取一个尺寸，焦点所在的窗格优先。
            for (doc, size) in found {
                if sizes.iter().all(|(other, _)| *other != doc) {
                    sizes.push((doc, size));
                }
            }
        }
        let mut wake: Option<Instant> = None;
        for (doc, size) in sizes {
            let plugins = self.plugins.as_mut()?;
            let Some(page) = plugins
                .pages
                .get_mut(doc)
                .filter(|p| p.size.size != Some(size))
            else {
                continue;
            };
            let process = (plugins.code.running.get_mut(&page.plugin))
                .filter(|p| p.opened.contains(&doc) && !p.reopen.contains(&doc));
            let Some(process) = process else {
                page.size.size = Some(size);
                continue;
            };
            if let Some(next) = (page.size.at)
                .map(|at| at + RESIZE_GAP)
                .filter(|&t| now < t)
            {
                wake = Some(wake.map_or(next, |soon| soon.min(next)));
                continue;
            }
            page.size = SentSize {
                size: Some(size),
                at: Some(now),
            };
            let mut fields = vec![
                ("page", Json::String(page.page.clone())),
                ("tab", Json::Number(doc.0 as f64)),
            ];
            fields.extend(page.size.fields());
            let body = messages::notification("winc/pageResized", Json::object(fields));
            process.send(body, now);
        }
        wake
    }
}
