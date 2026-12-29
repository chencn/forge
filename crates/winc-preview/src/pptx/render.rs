//! 将单页 PPTX 幻灯片渲染为精确比例的 SVG 矢量文档，交由 [`crate::svg::Drawing`] 光栅化。
//!
//! 文本排版直接调用调用方提供的 [`Glyphs`] 测量真实系统字形宽度，确保中英混排自动换行、
//! 垂直/水平对齐、自动缩字防溢出与裁剪边界准确，不出现文字重叠。

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::sync::Arc;

use roxmltree::{Document, Node};

use crate::convert::{html_attr, previewable_image};
use crate::image::Pixels;
use crate::ooxml::{attr, child, parse, parse_chart, part, rel_attr, relations};
use crate::svg::Glyphs;
use crate::zip::Archive;

mod chart;
mod shapes;
mod text;

use shapes::{append_box_transform, emit_arrowhead, shape_geometry_path, stroke_svg_attr};
use text::TextBoxOptions;

use super::theme::{
    BoxTransform, EMU_PER_PT, FillPaint, LEVELS, LevelStyle, MasterTxStyles, PlaceholderDef, Rgba,
    StrokePaint, Theme, collect_placeholders, contrast_text, find_placeholder, parse_background,
    parse_fill, parse_list_styles, parse_src_rect, parse_stroke, placeholder_key, svg_rgba,
};

/// 组合图形允许的最大嵌套深度。
const MAX_GROUP_DEPTH: usize = 32;

/// 跨页共享解码位图缓存的字节上限（64 MiB，对齐 [`crate::image::PAGE_PIXELS`] 与 PDF 单页位图上限）。
const MAX_IMAGE_CACHE_BYTES: usize = (crate::image::PAGE_PIXELS as usize) * 4;

/// 包内路径 `path` 是否指向可直接解码的位图（排除 SVG 与不可预览的媒体/字体）。
pub(super) fn is_raster_image_path(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    previewable_image(&lower) && lower != "svg"
}

/// 跨页共享的包内位图 LRU 解码缓存：母版/版式背景图与复用图标整份 PPTX 只解码一次，
/// 超出预算时按最近最少使用顺序淘汰旧页独享配图，避免清掉高频母版背景导致抖动。
#[derive(Default)]
pub(super) struct ImageCache {
    decoded: HashMap<String, Arc<Pixels>>,
    order: VecDeque<String>,
    /// 本页正在引用的图片路径，在本页 `Drawing` 解析完成前禁止被淘汰。
    pinned: HashSet<String>,
    failed: HashSet<String>,
    bytes: usize,
}

impl ImageCache {
    /// 开始构建新的一页：清空上一页的固定标记。
    pub(super) fn begin_slide(&mut self) {
        self.pinned.clear();
    }

    /// 结束当前页 `Drawing` 解析：解除本页固定并将跨页缓存回收到 [`MAX_IMAGE_CACHE_BYTES`]。
    pub(super) fn finish_slide(&mut self) {
        self.pinned.clear();
        self.evict_unpinned(MAX_IMAGE_CACHE_BYTES);
    }

    /// 获取或解码包内路径 `path` 对应的位图；不可预览或解码失败时返回 `false`。
    pub(super) fn ensure(&mut self, archive: &Archive<'_>, path: &str) -> bool {
        if self.decoded.contains_key(path) {
            self.pinned.insert(path.to_owned());
            self.touch(path);
            return true;
        }
        if self.failed.contains(path) {
            return false;
        }
        if !is_raster_image_path(path) {
            self.failed.insert(path.to_owned());
            return false;
        }
        let Some(Ok(raw)) = archive.read(path) else {
            self.failed.insert(path.to_owned());
            return false;
        };
        let Ok(pixels) = crate::image::decode_bytes(&raw) else {
            self.failed.insert(path.to_owned());
            return false;
        };
        let entry_bytes = pixels.rgba.len();
        if entry_bytes > MAX_IMAGE_CACHE_BYTES {
            self.failed.insert(path.to_owned());
            return false;
        }
        self.evict_unpinned(MAX_IMAGE_CACHE_BYTES.saturating_sub(entry_bytes));
        if self.bytes.saturating_add(entry_bytes) > MAX_IMAGE_CACHE_BYTES {
            return false;
        }
        self.bytes = self.bytes.saturating_add(entry_bytes);
        let key = path.to_owned();
        self.decoded.insert(key.clone(), Arc::new(pixels));
        self.pinned.insert(key.clone());
        self.order.push_back(key);
        true
    }

    /// 按 LRU 顺序淘汰未固定的旧页位图，直到总字节数不超过 `target_bytes` 或无可淘汰条目。
    fn evict_unpinned(&mut self, target_bytes: usize) {
        let mut idx = 0;
        while self.bytes > target_bytes && idx < self.order.len() {
            if self.pinned.contains(&self.order[idx]) {
                idx += 1;
                continue;
            }
            if let Some(oldest) = self.order.remove(idx)
                && let Some(removed) = self.decoded.remove(&oldest)
            {
                self.bytes = self.bytes.saturating_sub(removed.rgba.len());
            }
        }
    }

    fn touch(&mut self, path: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == path)
            && let Some(key) = self.order.remove(pos)
        {
            self.order.push_back(key);
        }
    }

    pub(super) fn map(&self) -> &HashMap<String, Arc<Pixels>> {
        &self.decoded
    }
}

/// 幻灯片上下文（包含主题、母版与版式继承信息）。
pub(super) struct SlideRenderInput<'a> {
    pub(super) archive: &'a Archive<'a>,
    pub(super) slide_number: usize,
    pub(super) slide_w: f32,
    pub(super) slide_h: f32,
    pub(super) theme: &'a Theme,
    pub(super) default_text_style: &'a [LevelStyle; LEVELS],
    pub(super) slide_doc: &'a Document<'a>,
    pub(super) slide_rels: &'a HashMap<String, (String, String)>,
    pub(super) layout_doc: Option<&'a Document<'a>>,
    pub(super) layout_rels: &'a HashMap<String, (String, String)>,
    pub(super) master_doc: Option<&'a Document<'a>>,
    pub(super) master_rels: &'a HashMap<String, (String, String)>,
    pub(super) glyphs: &'a dyn Glyphs,
    pub(super) images: &'a mut ImageCache,
}

/// 将单页幻灯片转换为完整 SVG 文档字符串。
pub(super) fn render_slide_svg(input: &mut SlideRenderInput<'_>) -> String {
    let mut theme = input.theme.clone();
    if let Some(master) = input.master_doc
        && let Some(clr_map) = child(master.root_element(), "clrMap")
    {
        theme.apply_clr_map(clr_map);
    }
    if let Some(ovr) = child(input.slide_doc.root_element(), "clrMapOvr")
        && let Some(override_map) = child(ovr, "overrideClrMapping")
    {
        theme.apply_clr_map(override_map);
    }

    let master_tx = input
        .master_doc
        .map(|d| MasterTxStyles::parse(d, &theme))
        .unwrap_or_default();
    let master_ph = input
        .master_doc
        .map(|d| collect_placeholders(d, &theme))
        .unwrap_or_default();
    let layout_ph = input
        .layout_doc
        .map(|d| collect_placeholders(d, &theme))
        .unwrap_or_default();

    let mut cx = SvgBuilder {
        archive: input.archive,
        theme: &theme,
        default_text_style: input.default_text_style,
        master_tx: &master_tx,
        master_ph: &master_ph,
        layout_ph: &layout_ph,
        glyphs: input.glyphs,
        slide_number: input.slide_number,
        slide_w: input.slide_w,
        slide_h: input.slide_h,
        defs: String::new(),
        body: String::new(),
        next_id: 1,
        active_drawings: Vec::new(),
        images: input.images,
    };

    // 1. 背景：幻灯片 -> 版式 -> 母版 -> 纯白。
    let bg = child(input.slide_doc.root_element(), "cSld")
        .and_then(|c| parse_background(c, &theme, input.slide_rels))
        .or_else(|| {
            input
                .layout_doc
                .and_then(|d| child(d.root_element(), "cSld"))
                .and_then(|c| parse_background(c, &theme, input.layout_rels))
        })
        .or_else(|| {
            input
                .master_doc
                .and_then(|d| child(d.root_element(), "cSld"))
                .and_then(|c| parse_background(c, &theme, input.master_rels))
        })
        .unwrap_or(FillPaint::Solid([255, 255, 255, 255]));
    let page_bg_color = match &bg {
        FillPaint::Solid(c) => *c,
        FillPaint::LinearGradient { stops, .. } | FillPaint::RadialGradient { stops } => {
            stops.first().map_or([255, 255, 255, 255], |(_, c)| *c)
        }
        _ => [255, 255, 255, 255],
    };
    cx.draw_background(&bg);

    // 2. 母版与版式上的非占位符装饰元素（除非显式 showMasterSp="0"）。
    let show_master_on_slide = attr(input.slide_doc.root_element(), "showMasterSp") != Some("0");
    let show_master_on_layout = input
        .layout_doc
        .is_none_or(|d| attr(d.root_element(), "showMasterSp") != Some("0"));
    if show_master_on_slide {
        if show_master_on_layout
            && let Some(master) = input.master_doc
            && let Some(sp_tree) =
                child(master.root_element(), "cSld").and_then(|c| child(c, "spTree"))
        {
            cx.walk_tree(
                sp_tree,
                input.master_rels,
                page_bg_color,
                true,
                (false, false),
                0,
            );
        }
        if let Some(layout) = input.layout_doc
            && let Some(sp_tree) =
                child(layout.root_element(), "cSld").and_then(|c| child(c, "spTree"))
        {
            cx.walk_tree(
                sp_tree,
                input.layout_rels,
                page_bg_color,
                true,
                (false, false),
                0,
            );
        }
    }

    // 3. 幻灯片自身图形树。
    if let Some(sp_tree) =
        child(input.slide_doc.root_element(), "cSld").and_then(|c| child(c, "spTree"))
    {
        cx.walk_tree(
            sp_tree,
            input.slide_rels,
            page_bg_color,
            false,
            (false, false),
            0,
        );
    }

    let mut svg = String::with_capacity(cx.defs.len() + cx.body.len() + 256);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.2}\" height=\"{:.2}\" viewBox=\"0 0 {:.2} {:.2}\">",
        input.slide_w, input.slide_h, input.slide_w, input.slide_h
    );
    if !cx.defs.is_empty() {
        svg.push_str("<defs>");
        svg.push_str(&cx.defs);
        svg.push_str("</defs>");
    }
    svg.push_str(&cx.body);
    svg.push_str("</svg>");
    svg
}

pub(super) struct SvgBuilder<'a> {
    archive: &'a Archive<'a>,
    theme: &'a Theme,
    default_text_style: &'a [LevelStyle; LEVELS],
    master_tx: &'a MasterTxStyles,
    master_ph: &'a [PlaceholderDef],
    layout_ph: &'a [PlaceholderDef],
    glyphs: &'a dyn Glyphs,
    slide_number: usize,
    slide_w: f32,
    slide_h: f32,
    defs: String,
    body: String,
    next_id: usize,
    active_drawings: Vec<String>,
    images: &'a mut ImageCache,
}

impl SvgBuilder<'_> {
    pub(super) fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}{}", self.next_id);
        self.next_id += 1;
        id
    }

    /// 确保包内图片 `path` 已解码进跨页共享缓存，并返回转义后的 SVG `href` 值。
    fn image_href(&mut self, path: &str) -> Option<String> {
        self.images
            .ensure(self.archive, path)
            .then(|| html_attr(path))
    }

    /// 绘制幻灯片背景。
    fn draw_background(&mut self, bg: &FillPaint) {
        let (w, h) = (self.slide_w, self.slide_h);
        match bg {
            FillPaint::None => {
                let _ = write!(
                    self.body,
                    "<rect x=\"0\" y=\"0\" width=\"{w:.2}\" height=\"{h:.2}\" fill=\"#ffffff\"/>"
                );
            }
            FillPaint::Image { path, crop } => {
                let _ = write!(
                    self.body,
                    "<rect x=\"0\" y=\"0\" width=\"{w:.2}\" height=\"{h:.2}\" fill=\"#ffffff\"/>"
                );
                self.emit_image_in_rect(path, [0.0, 0.0, w, h], *crop, None);
            }
            _ => {
                let fill_attr = self.fill_attr(bg);
                let _ = write!(
                    self.body,
                    "<rect x=\"0\" y=\"0\" width=\"{w:.2}\" height=\"{h:.2}\" {fill_attr}/>"
                );
            }
        }
    }

    /// 递归遍历 `<p:spTree>` 或 `<p:grpSp>`；`skip_placeholders` 用于母版/版式背景装饰层。
    /// `flipped` 记录祖先组合图形累计的水平/垂直镜像状态，供文本框抵消镜像以保持文字正向可读。
    fn walk_tree(
        &mut self,
        container: Node<'_, '_>,
        rels: &HashMap<String, (String, String)>,
        slide_bg: Rgba,
        skip_placeholders: bool,
        flipped: (bool, bool),
        depth: usize,
    ) {
        if depth > MAX_GROUP_DEPTH {
            return;
        }
        for node in container.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "sp" | "cxnSp" => {
                    if skip_placeholders && placeholder_key(node).is_some() {
                        continue;
                    }
                    self.draw_shape(node, rels, slide_bg, flipped);
                }
                "pic" => self.draw_picture(node, rels),
                "graphicFrame" => self.draw_graphic_frame(node, rels, slide_bg, depth),
                "grpSp" => self.draw_group(node, rels, slide_bg, skip_placeholders, flipped, depth),
                "AlternateContent" => {
                    let pick = child(node, "Fallback").or_else(|| child(node, "Choice"));
                    if let Some(pick) = pick {
                        self.walk_tree(pick, rels, slide_bg, skip_placeholders, flipped, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    /// 绘制组合图形（`<p:grpSp>`），把子元素坐标从 `(chOff, chExt)` 映射到 `(off, ext)`。
    fn draw_group(
        &mut self,
        grp: Node<'_, '_>,
        rels: &HashMap<String, (String, String)>,
        slide_bg: Rgba,
        skip_placeholders: bool,
        flipped: (bool, bool),
        depth: usize,
    ) {
        let xfrm = child(grp, "grpSpPr").and_then(|pr| child(pr, "xfrm"));
        let Some(xfrm) = xfrm else {
            self.walk_tree(grp, rels, slide_bg, skip_placeholders, flipped, depth + 1);
            return;
        };
        let Some(outer) = BoxTransform::parse(xfrm) else {
            self.walk_tree(grp, rels, slide_bg, skip_placeholders, flipped, depth + 1);
            return;
        };
        let ch_off = child(xfrm, "chOff").and_then(|n| {
            Some((
                attr(n, "x")?.parse::<f32>().ok()? / EMU_PER_PT,
                attr(n, "y")?.parse::<f32>().ok()? / EMU_PER_PT,
            ))
        });
        let ch_ext = child(xfrm, "chExt").and_then(|n| {
            Some((
                attr(n, "cx")?.parse::<f32>().ok()? / EMU_PER_PT,
                attr(n, "cy")?.parse::<f32>().ok()? / EMU_PER_PT,
            ))
        });

        let mut transforms = String::new();
        append_box_transform(&mut transforms, outer);
        if let (Some((cx, cy)), Some((cw, ch))) = (ch_off, ch_ext)
            && cw > 0.0
            && ch > 0.0
        {
            let sx = outer.w / cw;
            let sy = outer.h / ch;
            let _ = write!(
                transforms,
                " translate({:.3} {:.3}) scale({:.5} {:.5}) translate({:.3} {:.3})",
                outer.x, outer.y, sx, sy, -cx, -cy
            );
        }
        let next_flipped = (flipped.0 ^ outer.flip_h, flipped.1 ^ outer.flip_v);
        let _ = write!(self.body, "<g transform=\"{}\">", transforms.trim());
        self.walk_tree(
            grp,
            rels,
            slide_bg,
            skip_placeholders,
            next_flipped,
            depth + 1,
        );
        self.body.push_str("</g>");
    }

    /// 绘制普通形状、连接线或文本框（`<p:sp>` / `<p:cxnSp>`）。
    fn draw_shape(
        &mut self,
        sp: Node<'_, '_>,
        rels: &HashMap<String, (String, String)>,
        slide_bg: Rgba,
        flipped: (bool, bool),
    ) {
        let ph_key = placeholder_key(sp);
        let layout_ph = ph_key.and_then(|(k, i)| find_placeholder(self.layout_ph, k, i));
        let master_ph = ph_key.and_then(|(k, i)| find_placeholder(self.master_ph, k, i));

        let sp_pr = child(sp, "spPr");
        let xfrm = sp_pr
            .and_then(|pr| child(pr, "xfrm"))
            .and_then(BoxTransform::parse)
            .or_else(|| layout_ph.and_then(|p| p.xfrm))
            .or_else(|| master_ph.and_then(|p| p.xfrm));
        let Some(xfrm) = xfrm else {
            return;
        };
        if xfrm.w < 0.1 && xfrm.h < 0.1 {
            return;
        }

        // 解析 `<p:style>` 引用色作为默认填充/描边/字色回退。
        let style_node = child(sp, "style");
        let style_fill = style_node
            .and_then(|s| child(s, "fillRef"))
            .filter(|r| attr(*r, "idx") != Some("0"))
            .and_then(|r| self.theme.resolve_color(r, None));
        let style_stroke = style_node
            .and_then(|s| child(s, "lnRef"))
            .filter(|r| attr(*r, "idx") != Some("0"))
            .and_then(|r| self.theme.resolve_color(r, None));
        let style_font_color = style_node
            .and_then(|s| child(s, "fontRef"))
            .and_then(|r| self.theme.resolve_color(r, None));

        let is_connector = sp.tag_name().name() == "cxnSp";
        let fill = sp_pr
            .and_then(|pr| parse_fill(pr, self.theme, rels, None))
            .or_else(|| {
                if is_connector || ph_key.is_some() {
                    None
                } else {
                    style_fill.map(FillPaint::Solid)
                }
            })
            .unwrap_or(FillPaint::None);
        let stroke = match sp_pr.and_then(|pr| parse_stroke(pr, self.theme, None)) {
            Some(explicit) => explicit,
            None => style_stroke
                .filter(|_| !matches!(fill, FillPaint::None) || is_connector)
                .map(|color| StrokePaint {
                    color,
                    width_pt: 0.75,
                    dash: None,
                    head_arrow: false,
                    tail_arrow: false,
                }),
        };

        let prst = sp_pr
            .and_then(|pr| child(pr, "prstGeom"))
            .and_then(|g| attr(g, "prst"));
        let cust_geom = sp_pr.and_then(|pr| child(pr, "custGeom"));

        // 绘制形状本体（填充 + 描边）：应用旋转与水平/垂直镜像。
        let has_paint = !matches!(fill, FillPaint::None) || stroke.is_some();
        if has_paint {
            let mut geom_transform = String::new();
            append_box_transform(&mut geom_transform, xfrm);
            if !geom_transform.is_empty() {
                let _ = write!(self.body, "<g transform=\"{}\">", geom_transform.trim());
            }
            if let FillPaint::Image { path, crop } = &fill {
                let clip_path = shape_geometry_path(prst, sp_pr, cust_geom, xfrm.w, xfrm.h);
                self.emit_image_in_rect(
                    path,
                    [xfrm.x, xfrm.y, xfrm.w, xfrm.h],
                    *crop,
                    clip_path.as_deref(),
                );
                if let Some(st) = &stroke {
                    self.emit_shape_geometry(
                        prst,
                        sp_pr,
                        cust_geom,
                        xfrm,
                        &FillPaint::None,
                        Some(st),
                    );
                }
            } else {
                self.emit_shape_geometry(prst, sp_pr, cust_geom, xfrm, &fill, stroke.as_ref());
            }
            if !geom_transform.is_empty() {
                self.body.push_str("</g>");
            }
        }

        // 若形状带文字体（`<p:txBody>`）：ECMA-376 规定 flipH/flipV 仅翻转形状几何而不镜像文字，
        // 同时需抵消外层组合图形（`<p:grpSp>`）继承下来的镜像，确保文字始终正向可读。
        if let Some(tx_body) = child(sp, "txBody") {
            let text_xfrm = BoxTransform {
                rot_deg: if flipped.0 ^ flipped.1 {
                    -xfrm.rot_deg
                } else {
                    xfrm.rot_deg
                },
                flip_h: flipped.0,
                flip_v: flipped.1,
                ..xfrm
            };
            let mut text_transform = String::new();
            append_box_transform(&mut text_transform, text_xfrm);
            if !text_transform.is_empty() {
                let _ = write!(self.body, "<g transform=\"{}\">", text_transform.trim());
            }
            let effective_bg = match &fill {
                FillPaint::Solid(c) if c[3] > 180 => *c,
                FillPaint::LinearGradient { stops, .. } | FillPaint::RadialGradient { stops } => {
                    stops.first().map_or(slide_bg, |(_, c)| *c)
                }
                _ => slide_bg,
            };
            let inherited_levels = self.resolve_text_levels(ph_key, layout_ph, master_ph, tx_body);
            let inherited_anchor = layout_ph
                .and_then(|p| p.anchor.as_deref())
                .or_else(|| master_ph.and_then(|p| p.anchor.as_deref()));
            let is_title = matches!(ph_key.and_then(|(k, _)| k), Some("title" | "ctrTitle"));
            let is_subtitle = matches!(ph_key.and_then(|(k, _)| k), Some("subTitle"));
            let is_body = ph_key.is_some()
                && matches!(ph_key.and_then(|(k, _)| k), None | Some("body" | "obj"));
            let default_size = if is_title {
                36.0
            } else if is_subtitle {
                20.0
            } else if is_body {
                18.0
            } else {
                14.0
            };
            let default_color = style_font_color.unwrap_or_else(|| contrast_text(effective_bg));
            // 非占位符且有填充的形状（按钮/流程图框）默认文字水平垂直居中。
            let centered_shape = ph_key.is_none() && !matches!(fill, FillPaint::None);
            let opts = TextBoxOptions {
                x: xfrm.x,
                y: xfrm.y,
                w: xfrm.w,
                h: xfrm.h,
                levels: &inherited_levels,
                inherited_anchor,
                default_size_pt: default_size,
                default_color,
                is_title,
                is_body_placeholder: is_body,
                default_center: centered_shape,
                default_insets: (7.2, 3.6, 7.2, 3.6),
            };
            self.draw_text_body(tx_body, &opts);
            if !text_transform.is_empty() {
                self.body.push_str("</g>");
            }
        }
    }

    /// 合并文本默认样式继承链：`defaultTextStyle` -> `master.txStyles` -> `master_ph` -> `layout_ph` -> `txBody.lstStyle`。
    fn resolve_text_levels(
        &self,
        ph_key: Option<(Option<&str>, Option<&str>)>,
        layout_ph: Option<&PlaceholderDef>,
        master_ph: Option<&PlaceholderDef>,
        tx_body: Node<'_, '_>,
    ) -> [LevelStyle; LEVELS] {
        let master_group = match ph_key.and_then(|(k, _)| k) {
            Some("title" | "ctrTitle") => &self.master_tx.title,
            Some("body" | "obj" | "subTitle") => &self.master_tx.body,
            None if ph_key.is_some() => &self.master_tx.body,
            _ => &self.master_tx.other,
        };
        let local_lst = child(tx_body, "lstStyle").map(|ls| parse_list_styles(ls, self.theme));

        std::array::from_fn(|i| {
            let mut s = self.default_text_style[i].clone();
            s = s.merge(&master_group[i]);
            if let Some(mp) = master_ph {
                s = s.merge(&mp.levels[i]);
            }
            if let Some(lp) = layout_ph {
                s = s.merge(&lp.levels[i]);
            }
            if let Some(ll) = &local_lst {
                s = s.merge(&ll[i]);
            }
            s
        })
    }

    /// 绘制图片（`<p:pic>`），支持裁剪与非矩形遮罩（圆角、圆形头像等）。
    fn draw_picture(&mut self, pic: Node<'_, '_>, rels: &HashMap<String, (String, String)>) {
        let Some(sp_pr) = child(pic, "spPr") else {
            return;
        };
        let Some(xfrm) = child(sp_pr, "xfrm").and_then(BoxTransform::parse) else {
            return;
        };
        if xfrm.w < 0.5 || xfrm.h < 0.5 {
            return;
        }
        let Some(blip_fill) = child(pic, "blipFill") else {
            return;
        };
        let Some(embed) = blip_fill
            .descendants()
            .find(|n| n.tag_name().name() == "blip")
            .and_then(|b| rel_attr(b, "embed"))
        else {
            return;
        };
        let Some((_, path)) = rels.get(embed) else {
            return;
        };
        if path.contains("://") {
            return;
        }
        let crop = parse_src_rect(child(blip_fill, "srcRect"));
        let prst = child(sp_pr, "prstGeom").and_then(|g| attr(g, "prst"));
        let mask_path = prst
            .filter(|p| *p != "rect")
            .and_then(|p| shape_geometry_path(Some(p), Some(sp_pr), None, xfrm.w, xfrm.h));

        let mut g_transform = String::new();
        append_box_transform(&mut g_transform, xfrm);
        let has_transform = !g_transform.is_empty();
        if has_transform {
            let _ = write!(self.body, "<g transform=\"{}\">", g_transform.trim());
        }
        self.emit_image_in_rect(
            path,
            [xfrm.x, xfrm.y, xfrm.w, xfrm.h],
            crop,
            mask_path.as_deref(),
        );
        if let Some(Some(stroke)) = parse_stroke(sp_pr, self.theme, None) {
            self.emit_shape_geometry(
                prst,
                Some(sp_pr),
                None,
                xfrm,
                &FillPaint::None,
                Some(&stroke),
            );
        }
        if has_transform {
            self.body.push_str("</g>");
        }
    }

    /// 在 `rect`（`[x, y, w, h]`）矩形内放置裁剪后的图片，并可附带形状裁剪路径 `mask_path`（相对 `(0,0)`）。
    fn emit_image_in_rect(
        &mut self,
        path: &str,
        [x, y, w, h]: [f32; 4],
        crop: [f32; 4],
        mask_path: Option<&str>,
    ) {
        let Some(uri) = self.image_href(path) else {
            return;
        };
        let [cl, ct, cr, cb] = crop;
        let vis_w = (1.0 - cl - cr).max(0.05);
        let vis_h = (1.0 - ct - cb).max(0.05);
        let img_w = w / vis_w;
        let img_h = h / vis_h;
        let img_x = x - cl * img_w;
        let img_y = y - ct * img_h;

        let needs_clip = mask_path.is_some() || cl > 0.0 || ct > 0.0 || cr > 0.0 || cb > 0.0;
        if needs_clip {
            let clip_id = self.alloc_id("ic");
            if let Some(d) = mask_path {
                let _ = write!(
                    self.defs,
                    "<clipPath id=\"{clip_id}\"><path d=\"{d}\" transform=\"translate({x:.2} {y:.2})\"/></clipPath>"
                );
            } else {
                let _ = write!(
                    self.defs,
                    "<clipPath id=\"{clip_id}\"><rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\"/></clipPath>"
                );
            }
            let _ = write!(
                self.body,
                "<image href=\"{uri}\" x=\"{img_x:.2}\" y=\"{img_y:.2}\" width=\"{img_w:.2}\" height=\"{img_h:.2}\" preserveAspectRatio=\"none\" clip-path=\"url(#{clip_id})\"/>"
            );
        } else {
            let _ = write!(
                self.body,
                "<image href=\"{uri}\" x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" preserveAspectRatio=\"none\"/>"
            );
        }
    }

    /// 绘制图形框架（`<p:graphicFrame>`）：原生表格、矢量图表与 `SmartArt`。
    fn draw_graphic_frame(
        &mut self,
        frame: Node<'_, '_>,
        rels: &HashMap<String, (String, String)>,
        slide_bg: Rgba,
        depth: usize,
    ) {
        let Some(xfrm) = child(frame, "xfrm").and_then(BoxTransform::parse) else {
            return;
        };
        let Some(data) = child(frame, "graphic").and_then(|g| child(g, "graphicData")) else {
            return;
        };
        if let Some(tbl) = child(data, "tbl") {
            self.draw_table(tbl, xfrm, slide_bg);
            return;
        }
        if let Some(chart_node) = child(data, "chart")
            && let Some(id) = rel_attr(chart_node, "id")
            && let Some((_, path)) = rels.get(id)
        {
            let fallback = child(frame, "nvGraphicFramePr")
                .and_then(|nv| child(nv, "cNvPr"))
                .and_then(|pr| attr(pr, "title").or_else(|| attr(pr, "descr")));
            if let Some(chart_data) = parse_chart(self.archive, path, fallback) {
                self.draw_chart(&chart_data, xfrm, slide_bg);
            }
            return;
        }
        if let Some(rel_ids) = child(data, "relIds") {
            self.draw_smart_art(rel_ids, rels, xfrm, slide_bg, depth);
        }
    }

    /// 渲染 `DrawingML` 表格（`<a:tbl>`），支持列宽、行高、行列合并、表头/条纹配色与单元格文字排版。
    fn draw_table(&mut self, tbl: Node<'_, '_>, xfrm: BoxTransform, slide_bg: Rgba) {
        let raw_cols: Vec<f32> = child(tbl, "tblGrid")
            .into_iter()
            .flat_map(|g| g.children())
            .filter(|n| n.tag_name().name() == "gridCol")
            .filter_map(|c| attr(c, "w")?.parse::<f32>().ok())
            .map(|emu| (emu / EMU_PER_PT).max(8.0))
            .collect();
        let trs: Vec<Node<'_, '_>> = tbl
            .children()
            .filter(|n| n.tag_name().name() == "tr")
            .collect();
        if raw_cols.is_empty() || trs.is_empty() {
            return;
        }
        let col_sum: f32 = raw_cols.iter().sum();
        let col_scale = if col_sum > 0.0 && xfrm.w > 0.0 {
            xfrm.w / col_sum
        } else {
            1.0
        };
        let col_widths: Vec<f32> = raw_cols.iter().map(|w| w * col_scale).collect();
        let mut col_x = Vec::with_capacity(col_widths.len() + 1);
        col_x.push(xfrm.x);
        for w in &col_widths {
            col_x.push(col_x.last().copied().unwrap_or(xfrm.x) + w);
        }

        let raw_rows: Vec<f32> = trs
            .iter()
            .map(|tr| {
                attr(*tr, "h")
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|emu| (emu / EMU_PER_PT).max(16.0))
                    .unwrap_or(24.0)
            })
            .collect();
        let row_sum: f32 = raw_rows.iter().sum();
        let row_scale = if row_sum > 0.0 && xfrm.h > 0.0 && row_sum > xfrm.h * 1.15 {
            xfrm.h / row_sum
        } else {
            1.0
        };
        let row_heights: Vec<f32> = raw_rows.iter().map(|h| h * row_scale).collect();
        let mut row_y = Vec::with_capacity(row_heights.len() + 1);
        row_y.push(xfrm.y);
        for h in &row_heights {
            row_y.push(row_y.last().copied().unwrap_or(xfrm.y) + h);
        }

        let tbl_pr = child(tbl, "tblPr");
        let first_row = tbl_pr.is_none_or(|p| attr(p, "firstRow") != Some("0"));
        let band_row = tbl_pr.is_none_or(|p| attr(p, "bandRow") != Some("0"));
        let accent = self.theme.scheme_color("accent1");
        let band_fill = blend_rgba(accent, [255, 255, 255, 255], 0.14);
        let alt_fill = blend_rgba(accent, [255, 255, 255, 255], 0.05);
        let default_border = [208, 215, 222, 255];
        let empty_levels: [LevelStyle; LEVELS] = std::array::from_fn(|_| LevelStyle::default());
        let empty_rels = HashMap::new();

        for (r, tr) in trs.iter().enumerate() {
            let tcs: Vec<Node<'_, '_>> = tr
                .children()
                .filter(|n| n.tag_name().name() == "tc")
                .collect();
            for (c, tc) in tcs.iter().enumerate() {
                if c >= col_widths.len() {
                    break;
                }
                if matches!(attr(*tc, "hMerge"), Some("1" | "true"))
                    || matches!(attr(*tc, "vMerge"), Some("1" | "true"))
                {
                    continue;
                }
                let span_c = attr(*tc, "gridSpan")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, col_widths.len() - c);
                let span_r = attr(*tc, "rowSpan")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, row_heights.len() - r);
                let cx = col_x[c];
                let cy = row_y[r];
                let cw = col_x[c + span_c] - cx;
                let ch = row_y[r + span_r] - cy;

                let tc_pr = child(*tc, "tcPr");
                let explicit_fill =
                    tc_pr.and_then(|pr| parse_fill(pr, self.theme, &empty_rels, None));
                let cell_fill = match explicit_fill {
                    Some(f) => f,
                    None if first_row && r == 0 => FillPaint::Solid(accent),
                    None if band_row && r % 2 == 1 => FillPaint::Solid(band_fill),
                    None if band_row => FillPaint::Solid(alt_fill),
                    None => FillPaint::Solid([255, 255, 255, 255]),
                };
                let effective_bg = match &cell_fill {
                    FillPaint::Solid(c) => *c,
                    _ => slide_bg,
                };
                let fill_attr = self.fill_attr(&cell_fill);
                let (bhex, _) = svg_rgba(default_border);
                let _ = write!(
                    self.body,
                    "<rect x=\"{cx:.2}\" y=\"{cy:.2}\" width=\"{cw:.2}\" height=\"{ch:.2}\" {fill_attr} stroke=\"{bhex}\" stroke-width=\"0.6\"/>"
                );

                if let Some(tx_body) = child(*tc, "txBody") {
                    let mut cell_levels = empty_levels.clone();
                    if first_row && r == 0 {
                        cell_levels[0].bold = Some(true);
                    }
                    let opts = TextBoxOptions {
                        x: cx,
                        y: cy,
                        w: cw,
                        h: ch,
                        levels: &cell_levels,
                        inherited_anchor: Some("ctr"),
                        default_size_pt: 12.0,
                        default_color: contrast_text(effective_bg),
                        is_title: false,
                        is_body_placeholder: false,
                        default_center: false,
                        default_insets: (5.0, 3.0, 5.0, 3.0),
                    };
                    self.draw_text_body(tx_body, &opts);
                }
            }
        }
    }

    /// 渲染 `SmartArt`：优先绘制 `PowerPoint` 预生成的 `drawing*.xml` 图形树，缺失时按节点文字排卡片。
    fn draw_smart_art(
        &mut self,
        rel_ids: Node<'_, '_>,
        rels: &HashMap<String, (String, String)>,
        xfrm: BoxTransform,
        slide_bg: Rgba,
        depth: usize,
    ) {
        // 先检查关系中是否有预渲染的 diagramDrawing。
        if let Some((_, drawing_path)) = rels
            .values()
            .find(|(kind, _)| kind.ends_with("/diagramDrawing"))
            && !self
                .active_drawings
                .iter()
                .any(|p| p.eq_ignore_ascii_case(drawing_path))
            && let Ok(Some(bytes)) = part(self.archive, drawing_path)
            && let Ok(doc) = parse(&bytes, drawing_path)
            && let Some(sp_tree) = child(doc.root_element(), "spTree")
        {
            let draw_rels = relations(self.archive, drawing_path).unwrap_or_default();
            let _ = write!(
                self.body,
                "<g transform=\"translate({:.2} {:.2})\">",
                xfrm.x, xfrm.y
            );
            self.active_drawings.push(drawing_path.clone());
            self.walk_tree(
                sp_tree,
                &draw_rels,
                slide_bg,
                false,
                (false, false),
                depth + 1,
            );
            self.active_drawings.pop();
            self.body.push_str("</g>");
            return;
        }
        // 回退：从 data*.xml 提取节点文字，均匀排布为主题色卡片。
        let Some(id) = rel_attr(rel_ids, "dm") else {
            return;
        };
        let Some((_, path)) = rels.get(id) else {
            return;
        };
        let Some(Ok(bytes)) = self.archive.read(path) else {
            return;
        };
        let Ok(doc) = parse(&bytes, path) else {
            return;
        };
        let Some(pt_list) = child(doc.root_element(), "ptLst") else {
            return;
        };
        let items: Vec<String> = pt_list
            .children()
            .filter(|n| n.tag_name().name() == "pt")
            .filter(|n| !matches!(attr(*n, "type"), Some("pres" | "parTrans" | "sibTrans")))
            .filter_map(|pt| {
                let text: String = child(pt, "t")?
                    .descendants()
                    .filter(|n| n.tag_name().name() == "t")
                    .filter_map(|n| n.text())
                    .collect();
                let t = text.trim();
                (!t.is_empty()).then(|| t.to_owned())
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let n = items.len();
        let gap = 10.0;
        let card_w = ((xfrm.w - gap * (n.saturating_sub(1) as f32)) / n as f32).max(24.0);
        let card_h = (xfrm.h * 0.65).clamp(32.0, 120.0);
        let cy = xfrm.y + (xfrm.h - card_h) * 0.5;
        let families = self.theme.font_families(None, false);
        let family_attr = html_attr(&families.join(", "));
        for (i, item) in items.iter().enumerate() {
            let cx = xfrm.x + i as f32 * (card_w + gap);
            let bg = self.theme.accent(i);
            let (bg_hex, _) = svg_rgba(bg);
            let (fg_hex, _) = svg_rgba(contrast_text(bg));
            let _ = write!(
                self.body,
                "<rect x=\"{cx:.2}\" y=\"{cy:.2}\" width=\"{card_w:.2}\" height=\"{card_h:.2}\" rx=\"6\" fill=\"{bg_hex}\"/>"
            );
            let _ = write!(
                self.body,
                "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"middle\" font-family=\"{family_attr}\" font-size=\"12\" font-weight=\"600\" fill=\"{fg_hex}\">{}</text>",
                cx + card_w * 0.5,
                cy + card_h * 0.5 + 4.0,
                escape_xml(item)
            );
        }
    }

    /// 输出形状几何路径及其填充、描边、箭头。
    fn emit_shape_geometry(
        &mut self,
        prst: Option<&str>,
        sp_pr: Option<Node<'_, '_>>,
        cust_geom: Option<Node<'_, '_>>,
        xfrm: BoxTransform,
        fill: &FillPaint,
        stroke: Option<&StrokePaint>,
    ) {
        let fill_attr = self.fill_attr(fill);
        let stroke_attr = stroke.map_or_else(|| "stroke=\"none\"".to_owned(), stroke_svg_attr);

        // 直线/连接线（不填充，可选首尾箭头）。
        if matches!(prst, Some("line" | "straightConnector1")) {
            let x1 = xfrm.x;
            let y1 = xfrm.y;
            let x2 = xfrm.x + xfrm.w;
            let y2 = xfrm.y + xfrm.h;
            let _ = write!(
                self.body,
                "<line x1=\"{x1:.2}\" y1=\"{y1:.2}\" x2=\"{x2:.2}\" y2=\"{y2:.2}\" fill=\"none\" {stroke_attr}/>"
            );
            if let Some(st) = stroke {
                if st.head_arrow {
                    emit_arrowhead(&mut self.body, x2, y2, x1, y1, st);
                }
                if st.tail_arrow {
                    emit_arrowhead(&mut self.body, x1, y1, x2, y2, st);
                }
            }
            return;
        }

        if let Some(d) = shape_geometry_path(prst, sp_pr, cust_geom, xfrm.w, xfrm.h) {
            let _ = write!(
                self.body,
                "<path d=\"{d}\" transform=\"translate({:.2} {:.2})\" {fill_attr} {stroke_attr}/>",
                xfrm.x, xfrm.y
            );
        } else {
            let _ = write!(
                self.body,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" {fill_attr} {stroke_attr}/>",
                xfrm.x, xfrm.y, xfrm.w, xfrm.h
            );
        }
    }

    /// 返回 `fill="..."`（及 `fill-opacity`）SVG 属性串，渐变自动注册到 `<defs>`。
    fn fill_attr(&mut self, fill: &FillPaint) -> String {
        match fill {
            FillPaint::None | FillPaint::Image { .. } => "fill=\"none\"".to_owned(),
            FillPaint::Solid(c) => {
                let (hex, alpha) = svg_rgba(*c);
                match alpha {
                    Some(a) => format!("fill=\"{hex}\" fill-opacity=\"{a:.3}\""),
                    None => format!("fill=\"{hex}\""),
                }
            }
            FillPaint::LinearGradient { angle_deg, stops } => {
                let id = self.alloc_id("lg");
                let rad = angle_deg.to_radians();
                let (dx, dy) = (rad.cos(), rad.sin());
                let x1 = (0.5 - dx * 0.5) * 100.0;
                let y1 = (0.5 - dy * 0.5) * 100.0;
                let x2 = (0.5 + dx * 0.5) * 100.0;
                let y2 = (0.5 + dy * 0.5) * 100.0;
                let _ = write!(
                    self.defs,
                    "<linearGradient id=\"{id}\" x1=\"{x1:.1}%\" y1=\"{y1:.1}%\" x2=\"{x2:.1}%\" y2=\"{y2:.1}%\">"
                );
                for (pos, c) in stops {
                    let (hex, alpha) = svg_rgba(*c);
                    let op = alpha.map_or(String::new(), |a| format!(" stop-opacity=\"{a:.3}\""));
                    let _ = write!(
                        self.defs,
                        "<stop offset=\"{:.1}%\" stop-color=\"{hex}\"{op}/>",
                        pos * 100.0
                    );
                }
                self.defs.push_str("</linearGradient>");
                format!("fill=\"url(#{id})\"")
            }
            FillPaint::RadialGradient { stops } => {
                let id = self.alloc_id("rg");
                let _ = write!(
                    self.defs,
                    "<radialGradient id=\"{id}\" cx=\"50%\" cy=\"50%\" r=\"70%\">"
                );
                for (pos, c) in stops {
                    let (hex, alpha) = svg_rgba(*c);
                    let op = alpha.map_or(String::new(), |a| format!(" stop-opacity=\"{a:.3}\""));
                    let _ = write!(
                        self.defs,
                        "<stop offset=\"{:.1}%\" stop-color=\"{hex}\"{op}/>",
                        pos * 100.0
                    );
                }
                self.defs.push_str("</radialGradient>");
                format!("fill=\"url(#{id})\"")
            }
        }
    }
}

pub(super) fn blend_rgba(fg: Rgba, bg: Rgba, t: f32) -> Rgba {
    let mix = |a: u8, b: u8| {
        (f32::from(a) * t + f32::from(b) * (1.0 - t))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [mix(fg[0], bg[0]), mix(fg[1], bg[1]), mix(fg[2], bg[2]), 255]
}

pub(super) fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // 过滤 XML 1.0 非法控制字符，避免 roxmltree 解析失败。
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}
