//! 零依赖 PPTX 演示文稿逐页渲染预览（Office Open XML `PresentationML`）。
//!
//! 解析 `presentation.xml`、主题配色与字体方案（`theme*.xml`）、母版/版式继承（`slideMaster`、
//! `slideLayout`）、形状与连接线、图片裁剪与遮罩、真实字形测量的中英混排自动换行与防溢出、
//! 表格与矢量图表，并把每页转换为精确比例的 SVG 交由 [`crate::svg::Drawing`] 按目标分辨率光栅化。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use roxmltree::Node;
use winc_i18n::t;

use crate::image::Pixels;
use crate::ooxml::{attr, child, package_target, parse, part, rel_attr, relations};
use crate::pdf::{MAX_SIDE, OutlineItem, PageSize};
use crate::svg::{Drawing, Glyphs};
use crate::zip::{self, Archive};

mod render;
mod theme;

use render::{ImageCache, SlideRenderInput, is_raster_image_path, render_slide_svg};
use theme::{EMU_PER_PT, LEVELS, LevelStyle, Theme, parse_list_styles, placeholder_key};

/// 包关系中没有主演示文稿时的默认位置。
const DEFAULT_PRESENTATION: &str = "ppt/presentation.xml";

/// 能读的 pptx 文件大小上限（字节）：与 xlsx、docx、PDF 预览共用同一上限（256 MiB）。
const MAX_FILE: u64 = crate::table::MAX_FILE;

/// 最多打开的幻灯片页数上限，防止恶意文件通过海量重复引用耗尽内存或 CPU。
const MAX_SLIDES: usize = 2_000;

/// 单份演示文稿最多缓存的已解析页面矢量对象数量：覆盖视口与预取范围，避免翻页/缩放重复解析。
const MAX_DRAWING_CACHE: usize = 6;

/// 丢弃非预览部件的压缩字节达到该阈值（1 MiB）时裁剪 zip，释放内嵌字体与音视频占用的内存。
const COMPACT_MIN_SAVINGS: usize = 1 << 20;

/// 关系编号到 `(关系类型, 包内路径或外部地址)` 的映射。
type RelsMap = HashMap<String, (String, String)>;

/// 跨页共享的母版/版式部件解压缓存（同一份 PPT 通常只有 1 份母版、少量版式与主题）。
#[derive(Default)]
struct PartCache {
    /// 已解压的 XML 原始字节（`None` 表示不存在或读取失败）。
    xml: HashMap<String, Option<Arc<[u8]>>>,
    /// 已解析的关系表。
    rels: HashMap<String, Arc<RelsMap>>,
    /// 已解析的主题配色与字体。
    themes: HashMap<String, Option<Theme>>,
}

impl PartCache {
    fn xml_bytes(&mut self, archive: &Archive<'_>, path: &str) -> Option<Arc<[u8]>> {
        if let Some(cached) = self.xml.get(path) {
            return cached.clone();
        }
        let loaded = part(archive, path).ok().flatten().map(Arc::from);
        self.xml.insert(path.to_owned(), loaded.clone());
        loaded
    }

    fn part_rels(&mut self, archive: &Archive<'_>, path: &str) -> Arc<RelsMap> {
        if let Some(cached) = self.rels.get(path) {
            return Arc::clone(cached);
        }
        let loaded = Arc::new(relations(archive, path).unwrap_or_default());
        self.rels.insert(path.to_owned(), Arc::clone(&loaded));
        loaded
    }

    fn theme(&mut self, archive: &Archive<'_>, path: &str) -> Option<Theme> {
        if let Some(cached) = self.themes.get(path) {
            return cached.clone();
        }
        let parsed = self
            .xml_bytes(archive, path)
            .and_then(|bytes| parse(&bytes, path).ok().map(|doc| Theme::parse(&doc)));
        self.themes.insert(path.to_owned(), parsed.clone());
        parsed
    }
}

/// 默认幻灯片尺寸（4:3，9144000 × 6858000 EMU = 720 × 540 pt，ECMA-376 默认值）。
const DEFAULT_SLIDE_SIZE: PageSize = PageSize {
    width: 720.0,
    height: 540.0,
};

/// `path` 是否是 pptx 演示文稿（按扩展名判断，含启用宏的 pptm、模板 potx/potm 与放映 ppsx/ppsm）。
pub fn is_pptx(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["pptx", "pptm", "potx", "potm", "ppsx", "ppsm"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// 打开的 PPTX 演示文稿；按页懒渲染为指定分辨率的位图，供分页预览视图使用。
pub struct Deck {
    /// 整个 pptx 文件的原始字节（零拷贝给 `Archive::open` 按需解压各页部件）。
    bytes: Vec<u8>,
    /// 幻灯片逻辑尺寸（点，如 16:9 宽屏为 960 × 540 pt）。
    slide_size: PageSize,
    /// 各页大小（目前每页与 `slide_size` 一致），供分页视图排版。
    pages: Vec<PageSize>,
    /// 按播放顺序排列的各页 XML 路径（如 `ppt/slides/slide1.xml`）。
    slide_paths: Vec<String>,
    /// 演示文稿级主题（配色与字体方案）。
    theme: Theme,
    /// `<p:defaultTextStyle>` 9 级默认样式。
    default_text_style: [LevelStyle; LEVELS],
    /// 各页标题构成的侧栏目录。
    outline: Vec<OutlineItem>,
    /// 系统字形提供方，用于精确测量文本宽度与 SVG 字形光栅化。
    glyphs: Arc<dyn Glyphs>,
    /// 最近解析的页面矢量对象缓存（LRU），避免缩放与缩略图重复生成/解析 SVG。
    cache: RefCell<VecDeque<(usize, Arc<Drawing>)>>,
    /// 跨页共享的已解码包内位图缓存，避免母版背景图与复用图片重复解码与 base64 编解码。
    images: RefCell<ImageCache>,
    /// 跨页共享的母版/版式/主题缓存，避免翻页时重复解压与解析同一份母版和版式。
    parts: RefCell<PartCache>,
}

impl Deck {
    /// 读取磁盘或远端路径 `path` 上的 PPTX 演示文稿。
    ///
    /// # Errors
    ///
    /// 文件无法读取、不是普通文件、超过 256 MiB 或不是有效的 PPTX 包时返回给用户看的原因。
    pub fn open(path: &Path, glyphs: Arc<dyn Glyphs>) -> Result<Deck, String> {
        let metadata = winc_backend::fs::metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err(t!("preview-pptx-invalid").to_owned());
        }
        if metadata.len > MAX_FILE {
            return Err(t!("preview-pptx-too-large").to_owned());
        }
        let bytes = winc_backend::fs::read(path).map_err(|e| e.to_string())?;
        Self::from_bytes(bytes, glyphs)
    }

    /// 从内存字节打开 PPTX 演示文稿。
    ///
    /// # Errors
    ///
    /// 不是有效 zip、缺少主演示文稿、没有可显示的幻灯片或 XML 损坏时返回给用户看的原因。
    pub fn from_bytes(mut bytes: Vec<u8>, glyphs: Arc<dyn Glyphs>) -> Result<Deck, String> {
        let archive = open_archive(&bytes)?;
        let main = package_target(&archive).unwrap_or_else(|| DEFAULT_PRESENTATION.to_owned());
        let main_bytes = part(&archive, &main)?.ok_or(t!("preview-pptx-invalid"))?;
        let presentation = parse(&main_bytes, &main)?;
        let pres_rels = relations(&archive, &main)?;

        let slide_size = child(presentation.root_element(), "sldSz")
            .and_then(|sz| {
                let cx = attr(sz, "cx")?.parse::<f64>().ok()?;
                let cy = attr(sz, "cy")?.parse::<f64>().ok()?;
                let w = (cx / f64::from(EMU_PER_PT)).clamp(72.0, 4000.0);
                let h = (cy / f64::from(EMU_PER_PT)).clamp(72.0, 4000.0);
                Some(PageSize {
                    width: w,
                    height: h,
                })
            })
            .unwrap_or(DEFAULT_SLIDE_SIZE);

        let mut slide_paths = Vec::new();
        let mut seen = HashSet::new();
        if let Some(list) = child(presentation.root_element(), "sldIdLst") {
            for sld_id in list.children().filter(|n| n.tag_name().name() == "sldId") {
                if slide_paths.len() >= MAX_SLIDES {
                    break;
                }
                if let Some(id) = rel_attr(sld_id, "id")
                    && let Some((_, target)) = pres_rels.get(id)
                    && seen.insert(target.clone())
                    && archive
                        .names()
                        .any(|name| name.eq_ignore_ascii_case(target))
                {
                    slide_paths.push(target.clone());
                }
            }
        }
        if slide_paths.is_empty() {
            return Err(t!("preview-pptx-no-slides").to_owned());
        }

        // 加载演示文稿主题（先找 presentation.xml 关联的 theme，再回退首个 slideMaster 的 theme）。
        let theme = load_presentation_theme(&archive, &pres_rels);
        let default_text_style = child(presentation.root_element(), "defaultTextStyle")
            .map(|n| parse_list_styles(n, &theme))
            .unwrap_or_else(|| std::array::from_fn(|_| LevelStyle::default()));

        let outline = build_outline(&archive, &slide_paths);
        if archive.exceeded() {
            return Err(t!("preview-pptx-too-large").to_owned());
        }
        // 大包常内嵌几十 MB 字体（.fntdata）与音视频；打开阶段零重压缩剥离无关条目，释放常驻内存。
        if let Some(compacted) = archive.compact(COMPACT_MIN_SAVINGS, is_needed_pptx_part) {
            bytes = compacted;
        }
        let pages = vec![slide_size; slide_paths.len()];
        Ok(Deck {
            bytes,
            slide_size,
            pages,
            slide_paths,
            theme,
            default_text_style,
            outline,
            glyphs,
            cache: RefCell::new(VecDeque::new()),
            images: RefCell::new(ImageCache::default()),
            parts: RefCell::new(PartCache::default()),
        })
    }

    /// 各页幻灯片大小（点），按放映顺序排列；至少有一页。
    pub fn pages(&self) -> &[PageSize] {
        &self.pages
    }

    /// 各页幻灯片标题组成的目录，用于侧栏大纲跳转。
    pub fn outline(&self) -> Vec<OutlineItem> {
        self.outline.clone()
    }

    /// 把第 `index` 页（从 0 起）渲染为 `width × height` 物理像素的位图。
    ///
    /// # Errors
    ///
    /// 页号越界、目标尺寸非法或单页 XML/SVG 解析失败时返回给用户看的原因。
    pub fn render(&self, index: usize, width: u32, height: u32) -> Result<Pixels, String> {
        if index >= self.pages.len()
            || width == 0
            || height == 0
            || width > MAX_SIDE
            || height > MAX_SIDE
        {
            return Err(t!("preview-pptx-invalid").to_owned());
        }
        let drawing = self.slide_drawing(index)?;
        Ok(drawing.render(width, height))
    }

    /// 获取或生成第 `index` 页的矢量 [`Drawing`]，带 LRU 缓存。
    fn slide_drawing(&self, index: usize) -> Result<Arc<Drawing>, String> {
        {
            let mut cache = self.cache.borrow_mut();
            if let Some(pos) = cache.iter().position(|(i, _)| *i == index) {
                let entry = cache.remove(pos).unwrap();
                let drawing = Arc::clone(&entry.1);
                cache.push_back(entry);
                return Ok(drawing);
            }
        }
        self.images.borrow_mut().begin_slide();
        let svg = match self.slide_svg(index) {
            Ok(svg) => svg,
            Err(err) => {
                self.images.borrow_mut().finish_slide();
                return Err(err);
            }
        };
        let parsed = {
            let images = self.images.borrow();
            Drawing::parse_preloaded(&svg, Some(Arc::clone(&self.glyphs)), images.map())
        };
        self.images.borrow_mut().finish_slide();
        let drawing = Arc::new(parsed?);
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= MAX_DRAWING_CACHE {
            cache.pop_front();
        }
        cache.push_back((index, Arc::clone(&drawing)));
        Ok(drawing)
    }

    /// 生成第 `index` 页的 SVG 源码字符串。
    fn slide_svg(&self, index: usize) -> Result<String, String> {
        let archive = open_archive(&self.bytes)?;
        let slide_path = &self.slide_paths[index];
        let slide_bytes = part(&archive, slide_path)?.ok_or(t!("preview-pptx-invalid"))?;
        let slide_doc = parse(&slide_bytes, slide_path)?;
        let slide_rels = relations(&archive, slide_path)?;

        let mut parts = self.parts.borrow_mut();
        let layout_path = slide_rels
            .values()
            .find(|(k, _)| k.ends_with("/slideLayout"))
            .map(|(_, target)| target.clone());
        let layout_bytes = layout_path
            .as_deref()
            .and_then(|p| parts.xml_bytes(&archive, p));
        let layout_doc = layout_path
            .as_deref()
            .zip(layout_bytes.as_deref())
            .and_then(|(p, b)| parse(b, p).ok());
        let layout_rels = layout_path
            .as_deref()
            .map(|p| parts.part_rels(&archive, p))
            .unwrap_or_default();

        let master_path = layout_rels
            .values()
            .find(|(k, _)| k.ends_with("/slideMaster"))
            .map(|(_, target)| target.clone());
        let master_bytes = master_path
            .as_deref()
            .and_then(|p| parts.xml_bytes(&archive, p));
        let master_doc = master_path
            .as_deref()
            .zip(master_bytes.as_deref())
            .and_then(|(p, b)| parse(b, p).ok());
        let master_rels = master_path
            .as_deref()
            .map(|p| parts.part_rels(&archive, p))
            .unwrap_or_default();

        // 若该页所用的母版绑定了独立 theme，优先用母版自己的 theme。
        let master_theme = master_rels
            .values()
            .find(|(k, _)| k.ends_with("/theme"))
            .and_then(|(_, tp)| parts.theme(&archive, tp));
        drop(parts);
        let active_theme = master_theme.as_ref().unwrap_or(&self.theme);

        let mut images = self.images.borrow_mut();
        let svg = render_slide_svg(&mut SlideRenderInput {
            archive: &archive,
            slide_number: index + 1,
            slide_w: self.slide_size.width as f32,
            slide_h: self.slide_size.height as f32,
            theme: active_theme,
            default_text_style: &self.default_text_style,
            slide_doc: &slide_doc,
            slide_rels: &slide_rels,
            layout_doc: layout_doc.as_ref(),
            layout_rels: &layout_rels,
            master_doc: master_doc.as_ref(),
            master_rels: &master_rels,
            glyphs: self.glyphs.as_ref(),
            images: &mut images,
        });
        if archive.exceeded() {
            return Err(t!("preview-pptx-too-large").to_owned());
        }
        Ok(svg)
    }
}

fn open_archive(bytes: &[u8]) -> Result<Archive<'_>, String> {
    Archive::open(bytes).map_err(|e| match e {
        zip::Error::Invalid => t!("preview-pptx-invalid").to_owned(),
        zip::Error::Unsupported => t!("preview-pptx-unsupported").to_owned(),
        zip::Error::TooLarge => t!("preview-pptx-too-large").to_owned(),
    })
}

fn load_presentation_theme(
    archive: &Archive<'_>,
    pres_rels: &std::collections::HashMap<String, (String, String)>,
) -> Theme {
    let direct = pres_rels
        .values()
        .find(|(k, _)| k.ends_with("/theme"))
        .map(|(_, p)| p.clone());
    let from_master = || {
        let (_, master_path) = pres_rels
            .values()
            .find(|(k, _)| k.ends_with("/slideMaster"))?;
        let master_rels = relations(archive, master_path).ok()?;
        master_rels
            .values()
            .find(|(k, _)| k.ends_with("/theme"))
            .map(|(_, p)| p.clone())
    };
    let theme_path = direct.or_else(from_master);
    theme_path
        .as_deref()
        .and_then(|p| {
            let bytes = part(archive, p).ok()??;
            let doc = parse(&bytes, p).ok()?;
            Some(Theme::parse(&doc))
        })
        .unwrap_or_default()
}

/// 快速扫描各页标题占位符，构造侧栏目录（`OutlineItem`）。
fn build_outline(archive: &Archive<'_>, slide_paths: &[String]) -> Vec<OutlineItem> {
    slide_paths
        .iter()
        .enumerate()
        .map(|(index, slide_path)| {
            let title = part(archive, slide_path).ok().flatten().and_then(|bytes| {
                let doc = parse(&bytes, slide_path).ok()?;
                extract_slide_title(doc.root_element())
            });
            let label = match title {
                Some(t) => t!(
                    "preview-pptx-slide-titled",
                    number = (index + 1).to_string(),
                    title = t
                ),
                None => t!("preview-pptx-slide", number = (index + 1).to_string()),
            };
            OutlineItem {
                title: label,
                level: 0,
                page: Some(index),
                top: Some(0.0),
            }
        })
        .collect()
}

fn extract_slide_title(root: Node<'_, '_>) -> Option<String> {
    let sp_tree = child(root, "cSld").and_then(|c| child(c, "spTree"))?;
    for sp in sp_tree.children().filter(|n| n.tag_name().name() == "sp") {
        let Some((kind, _)) = placeholder_key(sp) else {
            continue;
        };
        if !matches!(kind, Some("title" | "ctrTitle")) {
            continue;
        }
        let Some(tx_body) = child(sp, "txBody") else {
            continue;
        };
        let text: String = tx_body
            .descendants()
            .filter(|n| n.tag_name().name() == "t")
            .filter_map(|n| n.text())
            .collect();
        let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

/// 预览幻灯片所需的包内部件：XML、关系文件与可解码位图（跳过内嵌字体、音视频等大体积无关文件）。
fn is_needed_pptx_part(name: &str) -> bool {
    is_raster_image_path(name)
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("xml") || ext.eq_ignore_ascii_case("rels")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::{FontMetrics, Glyph};

    /// 简化方框字形提供方，供单测验证文本测量、换行与光栅化像素输出。
    struct TestGlyphs;

    impl Glyphs for TestGlyphs {
        fn glyph(&self, _: &[String], _: u16, _: bool, c: char) -> Option<Glyph> {
            if c.is_whitespace() {
                return Some(Glyph {
                    outline: Arc::from([]),
                    advance: 0.3,
                });
            }
            let w = if c.is_ascii() { 0.55 } else { 1.0 };
            let outline = vec![
                zeno::Command::MoveTo(zeno::Point::new(0.05, -0.75)),
                zeno::Command::LineTo(zeno::Point::new(w - 0.05, -0.75)),
                zeno::Command::LineTo(zeno::Point::new(w - 0.05, 0.0)),
                zeno::Command::LineTo(zeno::Point::new(0.05, 0.0)),
                zeno::Command::Close,
            ];
            Some(Glyph {
                outline: Arc::from(outline),
                advance: w,
            })
        }

        fn metrics(&self, _: &[String], _: u16, _: bool) -> FontMetrics {
            FontMetrics {
                ascent: 0.85,
                descent: -0.2,
                x_height: 0.5,
            }
        }
    }

    #[test]
    fn renders_16_9_slides_with_theme_table_chart_and_guards_invalid_input() {
        let rels_root = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#;

        // 16:9 宽屏（12192000 x 6858000 EMU = 960 x 540 pt），含重复 rId1 验证去重
        let presentation = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
    <p:sldId id="257" r:id="rId1"/>
    <p:sldId id="258" r:id="rId2"/>
  </p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#;

        let pres_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
  <Relationship Id="rIdT" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
</Relationships>"#;

        let theme_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <a:themeElements>
    <a:clrScheme name="Winc">
      <a:dk1><a:srgbClr val="1E293B"/></a:dk1>
      <a:lt1><a:srgbClr val="F8FAFC"/></a:lt1>
      <a:accent1><a:srgbClr val="2563EB"/></a:accent1>
      <a:accent2><a:srgbClr val="F97316"/></a:accent2>
    </a:clrScheme>
  </a:themeElements>
</a:theme>"#;

        let slide1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:bg><p:bgPr><a:solidFill><a:srgbClr val="0F172A"/></a:solidFill></p:bgPr></p:bg>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title"/><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="914400" y="1371600"/><a:ext cx="10363200" cy="1371600"/></a:xfrm></p:spPr>
        <p:txBody><a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="4000" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>Q4 Architecture</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Badge"/><p:nvPr/></p:nvSpPr>
        <p:spPr>
          <a:xfrm><a:off x="4572000" y="3429000"/><a:ext cx="3048000" cy="762000"/></a:xfrm>
          <a:prstGeom prst="roundRect"/>
          <a:solidFill><a:schemeClr val="accent1"/></a:solidFill>
        </p:spPr>
        <p:txBody><a:p><a:r><a:rPr sz="1800" b="1"/><a:t>Zero Dependencies</a:t></a:r></a:p></p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

        let slide2 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
       xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:spTree>
      <p:graphicFrame>
        <p:nvGraphicFramePr><p:cNvPr id="4" name="Table"/><p:nvPr/></p:nvGraphicFramePr>
        <p:xfrm><a:off x="609600" y="914400"/><a:ext cx="5000000" cy="2400000"/></p:xfrm>
        <a:graphic><a:graphicData><a:tbl>
          <a:tblGrid><a:gridCol w="2500000"/><a:gridCol w="2500000"/></a:tblGrid>
          <a:tr h="600000">
            <a:tc><a:txBody><a:p><a:r><a:t>Metric</a:t></a:r></a:p></a:txBody></a:tc>
            <a:tc><a:txBody><a:p><a:r><a:t>Value</a:t></a:r></a:p></a:txBody></a:tc>
          </a:tr>
          <a:tr h="600000">
            <a:tc><a:txBody><a:p><a:r><a:t>Latency</a:t></a:r></a:p></a:txBody></a:tc>
            <a:tc><a:txBody><a:p><a:r><a:t>12ms</a:t></a:r></a:p></a:txBody></a:tc>
          </a:tr>
        </a:tbl></a:graphicData></a:graphic>
      </p:graphicFrame>
      <p:graphicFrame>
        <p:nvGraphicFramePr><p:cNvPr id="5" name="Chart"/><p:nvPr/></p:nvGraphicFramePr>
        <p:xfrm><a:off x="6096000" y="914400"/><a:ext cx="5400000" cy="4200000"/></p:xfrm>
        <a:graphic><a:graphicData><c:chart r:id="rIdChart"/></a:graphicData></a:graphic>
      </p:graphicFrame>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

        let slide2_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdChart" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/>
</Relationships>"#;

        let chart1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
              xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <c:chart>
    <c:title><c:tx><c:rich><a:p><a:r><a:t>Share</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea><c:pieChart><c:ser>
      <c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat>
      <c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>70</c:v></c:pt><c:pt idx="1"><c:v>30</c:v></c:pt></c:numCache></c:numRef></c:val>
    </c:ser></c:pieChart></c:plotArea>
  </c:chart>
</c:chartSpace>"#;

        let unused_font = vec![0x42u8; COMPACT_MIN_SAVINGS + 4096];
        let zip = crate::zip::build(
            &[
                ("_rels/.rels", rels_root),
                ("ppt/presentation.xml", presentation),
                ("ppt/_rels/presentation.xml.rels", pres_rels),
                ("ppt/theme/theme1.xml", theme_xml),
                ("ppt/slides/slide1.xml", slide1),
                ("ppt/slides/slide2.xml", slide2),
                ("ppt/slides/_rels/slide2.xml.rels", slide2_rels),
                ("ppt/charts/chart1.xml", chart1),
                ("ppt/fonts/font1.fntdata", &unused_font),
            ],
            false,
        );

        let glyphs: Arc<dyn Glyphs> = Arc::new(TestGlyphs);
        let deck = Deck::from_bytes(zip, Arc::clone(&glyphs)).expect("valid pptx");
        // 大体积内嵌字体（.fntdata）在打开阶段被零重压缩剥离，不常驻内存。
        assert!(deck.bytes.len() < COMPACT_MIN_SAVINGS);
        assert_eq!(deck.pages().len(), 2);
        assert!((deck.pages()[0].width - 960.0).abs() < 0.1);
        assert!((deck.pages()[0].height - 540.0).abs() < 0.1);
        assert!(deck.outline()[0].title.contains("Q4 Architecture"));

        // 第 1 页（深蓝背景 + 白色标题 + 强调色圆角徽章）应渲染出多种颜色像素。
        let px1 = deck.render(0, 480, 270).expect("render slide 1");
        assert_eq!((px1.width, px1.height), (480, 270));
        assert_eq!(px1.rgba[0..4], [0x0f, 0x17, 0x2a, 0xff]);
        assert!(
            px1.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 200 && p[1] > 200)
        );

        // 第 2 页（表格 + 饼图）也应正常渲染且含主题色像素。
        let px2 = deck.render(1, 480, 270).expect("render slide 2");
        assert!(
            px2.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > 200 && p[0] < 80)
        );

        // 越界与损坏输入防护。
        assert!(deck.render(2, 480, 270).is_err());
        assert!(Deck::from_bytes(b"not a zip".to_vec(), glyphs).is_err());
    }
}
