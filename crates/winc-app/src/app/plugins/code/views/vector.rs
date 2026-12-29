//! 矢量页只接受文档内部引用。解析、局部绘制和释放都在后台进行。

use super::*;
use winc_preview::svg::Drawing;

/// 在后台释放的矢量图。
pub(super) struct Page(Option<Arc<Drawing>>);

impl Drop for Page {
    fn drop(&mut self) {
        if let Some(drawing) = self.0.take() {
            winc_editor::background::spawn(move || drop(drawing));
        }
    }
}

impl Page {
    /// 拒绝外部资源和超出存储限制的页面。
    pub fn parse(result: &Json) -> Option<Self> {
        let xml = result.get("svg")?.as_str()?;
        if xml.contains("<!DOCTYPE")
            || xml.contains("data:")
            || xml.contains("@import")
            || winc_preview::xml::nesting_exceeds(xml, winc_preview::xml::MAX_NESTING)
        {
            return None;
        }
        let dom = roxmltree::Document::parse(xml).ok()?;
        for node in dom.descendants().filter(roxmltree::Node::is_element) {
            if matches!(
                node.tag_name().name(),
                "image" | "filter" | "script" | "foreignObject" | "style" | "text" | "feImage"
            ) {
                return None;
            }
            for a in node.attributes() {
                if a.name() == "href" && !a.value().starts_with('#')
                    || a.value().split("url(").skip(1).any(|s| !s.starts_with('#'))
                    || a.name().eq_ignore_ascii_case("filter")
                    || (a.name().eq_ignore_ascii_case("style")
                        && a.value().split(';').any(|decl| {
                            decl.split_once(':')
                                .is_some_and(|(prop, _)| prop.trim().eq_ignore_ascii_case("filter"))
                        }))
                {
                    return None;
                }
            }
        }
        let drawing = Drawing::parse_icon(xml).ok()?;
        (drawing.missing.is_empty() && drawing.storage() <= 2 << 20)
            .then(|| Self(Some(Arc::new(drawing))))
    }
}

/// 按快照和页号缓存最近解码的矢量图。
#[derive(Default)]
pub(super) struct Pages(VecDeque<(u64, usize, Page)>);

impl Pages {
    /// 取得供后台绘制的共享图形。
    pub fn get(&self, snapshot: u64, index: usize) -> Option<Arc<Drawing>> {
        self.0
            .iter()
            .find(|(s, i, _)| *s == snapshot && *i == index)?
            .2
            .0
            .clone()
    }

    /// 达到容量后先移除最早的页面。
    pub fn insert(&mut self, snapshot: u64, index: usize, page: Page) {
        if self.0.len() >= 8 {
            self.0.pop_front();
        }
        self.0.push_back((snapshot, index, page));
    }

    /// 释放指定快照的全部矢量页。
    pub fn forget(&mut self, snapshot: u64) {
        self.0.retain(|(s, _, _)| *s != snapshot);
    }
}

#[cfg(test)]
#[test]
fn rejects_css_filter_attributes() {
    for svg in [
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g filter="blur(10px)"/></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g style="filter:blur(5px)"/></svg>"#,
    ] {
        let params = Json::object([("svg", Json::String(svg.into()))]);
        assert!(Page::parse(&params).is_none(), "{svg}");
    }
    let allowed = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g style="color-interpolation-filters:sRGB"/></svg>"#;
    assert!(Page::parse(&Json::object([("svg", Json::String(allowed.into()))])).is_some());
    let deep = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}{}</svg>"#,
        "<g>".repeat(600),
        "</g>".repeat(600)
    );
    assert!(Page::parse(&Json::object([("svg", Json::String(deep))])).is_none());
}
