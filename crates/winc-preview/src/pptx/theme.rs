//! PPTX 主题配色、字体方案、颜色变换、填充/描边与母版/版式占位符继承。

use std::collections::HashMap;

use roxmltree::{Document, Node};

use crate::ooxml::{attr, child, parse_hex_rgb as ooxml_hex_rgb, rel_attr};

/// 1 点（pt）等于 12700 EMU。
pub(super) const EMU_PER_PT: f32 = 12_700.0;

/// 列表/大纲层级数量（DrawingML `lvl1pPr`..`lvl9pPr`）。
pub(super) const LEVELS: usize = 9;

/// RGBA 颜色（0..=255，非预乘）。
pub(super) type Rgba = [u8; 4];

/// 主题配色与字体方案（`ppt/theme/theme*.xml`）。
#[derive(Debug, Clone)]
pub(super) struct Theme {
    /// 配色表：`dk1`、`lt1`、`dk2`、`lt2`、`accent1`..`accent6`、`hlink`、`folHlink`。
    pub(super) colors: HashMap<String, Rgba>,
    /// 颜色映射（`slideMaster` `<p:clrMap>`）：`bg1`/`tx1`/`bg2`/`tx2` 等逻辑名到配色表键名。
    pub(super) clr_map: HashMap<String, String>,
    /// 标题字族（Latin + East Asian）。
    pub(super) major_latin: String,
    pub(super) major_ea: String,
    /// 正文字族（Latin + East Asian）。
    pub(super) minor_latin: String,
    pub(super) minor_ea: String,
}

impl Default for Theme {
    fn default() -> Self {
        let mut colors = HashMap::new();
        for (k, hex) in [
            ("dk1", 0x000000),
            ("lt1", 0xFFFFFF),
            ("dk2", 0x44546A),
            ("lt2", 0xE7E6E6),
            ("accent1", 0x4472C4),
            ("accent2", 0xED7D31),
            ("accent3", 0xA5A5A5),
            ("accent4", 0xFFC000),
            ("accent5", 0x5B9BD5),
            ("accent6", 0x70AD47),
            ("hlink", 0x0563C1),
            ("folHlink", 0x954F72),
        ] {
            colors.insert(k.to_owned(), rgb_hex(hex));
        }
        let mut clr_map = HashMap::new();
        for (k, v) in [
            ("bg1", "lt1"),
            ("tx1", "dk1"),
            ("bg2", "lt2"),
            ("tx2", "dk2"),
            ("accent1", "accent1"),
            ("accent2", "accent2"),
            ("accent3", "accent3"),
            ("accent4", "accent4"),
            ("accent5", "accent5"),
            ("accent6", "accent6"),
            ("hlink", "hlink"),
            ("folHlink", "folHlink"),
        ] {
            clr_map.insert(k.to_owned(), v.to_owned());
        }
        Theme {
            colors,
            clr_map,
            major_latin: "Calibri Light".to_owned(),
            major_ea: "PingFang SC".to_owned(),
            minor_latin: "Calibri".to_owned(),
            minor_ea: "PingFang SC".to_owned(),
        }
    }
}

impl Theme {
    /// 从 `ppt/theme/theme*.xml` 读取主题配色与字体。
    pub(super) fn parse(doc: &Document<'_>) -> Theme {
        let mut theme = Theme::default();
        let Some(elements) = child(doc.root_element(), "themeElements") else {
            return theme;
        };
        if let Some(scheme) = child(elements, "clrScheme") {
            for entry in scheme.children().filter(Node::is_element) {
                if let Some(rgba) = entry
                    .children()
                    .find(Node::is_element)
                    .and_then(|c| theme.resolve_color_node(c, None))
                {
                    theme
                        .colors
                        .insert(entry.tag_name().name().to_owned(), rgba);
                }
            }
        }
        if let Some(fonts) = child(elements, "fontScheme") {
            if let Some(major) = child(fonts, "majorFont") {
                if let Some(f) = child(major, "latin").and_then(|n| attr(n, "typeface"))
                    && !f.is_empty()
                {
                    theme.major_latin = f.to_owned();
                }
                if let Some(f) = child(major, "ea").and_then(|n| attr(n, "typeface"))
                    && !f.is_empty()
                {
                    theme.major_ea = f.to_owned();
                }
            }
            if let Some(minor) = child(fonts, "minorFont") {
                if let Some(f) = child(minor, "latin").and_then(|n| attr(n, "typeface"))
                    && !f.is_empty()
                {
                    theme.minor_latin = f.to_owned();
                }
                if let Some(f) = child(minor, "ea").and_then(|n| attr(n, "typeface"))
                    && !f.is_empty()
                {
                    theme.minor_ea = f.to_owned();
                }
            }
        }
        theme
    }

    /// 用母版或幻灯片上的 `<p:clrMap>` / `<p:clrMapOvr>` 更新逻辑颜色映射。
    pub(super) fn apply_clr_map(&mut self, node: Node<'_, '_>) {
        for a in node.attributes() {
            let name = a.name();
            if matches!(
                name,
                "bg1"
                    | "tx1"
                    | "bg2"
                    | "tx2"
                    | "accent1"
                    | "accent2"
                    | "accent3"
                    | "accent4"
                    | "accent5"
                    | "accent6"
                    | "hlink"
                    | "folHlink"
            ) {
                self.clr_map.insert(name.to_owned(), a.value().to_owned());
            }
        }
    }

    /// 按逻辑名（`tx1`、`bg1`、`accent1` 等）读取主题色。
    pub(super) fn scheme_color(&self, name: &str) -> Rgba {
        let mapped = self.clr_map.get(name).map_or(name, String::as_str);
        self.colors
            .get(mapped)
            .or_else(|| self.colors.get(name))
            .copied()
            .unwrap_or([0, 0, 0, 255])
    }

    /// 返回第 `index` 个强调色（循环取 `accent1`..`accent6`，用于图表系列配色）。
    pub(super) fn accent(&self, index: usize) -> Rgba {
        const KEYS: [&str; 6] = [
            "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
        ];
        self.scheme_color(KEYS[index % KEYS.len()])
    }

    /// 返回字族回退列表：`+mj-lt`/`+mn-lt` 等主题引用解析为具体字族，并附带中文字体与 `sans-serif`。
    pub(super) fn font_families(&self, explicit: Option<&str>, is_title: bool) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |name: &str| {
            let trimmed = name.trim();
            if !trimmed.is_empty() && !out.iter().any(|s: &String| s.eq_ignore_ascii_case(trimmed))
            {
                out.push(trimmed.to_owned());
            }
        };
        match explicit {
            Some("+mj-lt") => {
                push(&self.major_latin);
                push(&self.major_ea);
            }
            Some("+mj-ea") => {
                push(&self.major_ea);
                push(&self.major_latin);
            }
            Some("+mn-lt") => {
                push(&self.minor_latin);
                push(&self.minor_ea);
            }
            Some("+mn-ea") => {
                push(&self.minor_ea);
                push(&self.minor_latin);
            }
            Some(name) if !name.is_empty() => {
                push(name);
                push(if is_title {
                    &self.major_ea
                } else {
                    &self.minor_ea
                });
            }
            _ if is_title => {
                push(&self.major_latin);
                push(&self.major_ea);
            }
            _ => {
                push(&self.minor_latin);
                push(&self.minor_ea);
            }
        }
        push("PingFang SC");
        push("Microsoft YaHei");
        push("sans-serif");
        out
    }

    /// 在容器节点（如 `<a:solidFill>`、`<a:gs>`、`<a:fillRef>`）下查找并解析第一个颜色子节点。
    pub(super) fn resolve_color(&self, parent: Node<'_, '_>, ph_clr: Option<Rgba>) -> Option<Rgba> {
        parent
            .children()
            .filter(Node::is_element)
            .find_map(|n| self.resolve_color_node(n, ph_clr))
    }

    /// 解析单个颜色节点（`srgbClr`、`schemeClr`、`sysClr`、`prstClr`）并应用其颜色变换子元素。
    pub(super) fn resolve_color_node(
        &self,
        node: Node<'_, '_>,
        ph_clr: Option<Rgba>,
    ) -> Option<Rgba> {
        let base = match node.tag_name().name() {
            "srgbClr" => parse_hex_rgb(attr(node, "val")?)?,
            "schemeClr" => {
                let val = attr(node, "val")?;
                if val == "phClr" {
                    ph_clr.unwrap_or_else(|| self.scheme_color("accent1"))
                } else {
                    self.scheme_color(val)
                }
            }
            "sysClr" => attr(node, "lastClr")
                .and_then(parse_hex_rgb)
                .unwrap_or([0, 0, 0, 255]),
            "prstClr" => preset_color(attr(node, "val")?)?,
            "scrgbClr" => {
                let pct = |k| {
                    attr(node, k)
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(0.0)
                        / 100_000.0
                };
                [
                    (pct("r").clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pct("g").clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pct("b").clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]
            }
            _ => return None,
        };
        Some(apply_color_transforms(base, node))
    }
}

/// 形状或背景的填充方式。
#[derive(Debug, Clone)]
pub(super) enum FillPaint {
    None,
    Solid(Rgba),
    LinearGradient {
        /// 角度（度，OOXML 中 0° 为从左到右，90° 为从上到下）。
        angle_deg: f32,
        stops: Vec<(f32, Rgba)>,
    },
    RadialGradient {
        stops: Vec<(f32, Rgba)>,
    },
    Image {
        /// 压缩包内的图片路径。
        path: String,
        /// 裁剪比例 `(left, top, right, bottom)`，范围 `0.0..1.0`。
        crop: [f32; 4],
    },
}

/// 描边样式。
#[derive(Debug, Clone)]
pub(super) struct StrokePaint {
    pub(super) color: Rgba,
    /// 线宽（pt）。
    pub(super) width_pt: f32,
    pub(super) dash: Option<&'static str>,
    pub(super) head_arrow: bool,
    pub(super) tail_arrow: bool,
}

/// 从 `<p:spPr>` 或 `<p:bgPr>` 解析填充；未写明时返回 `None`（调用方可回退到 `<p:style>` 或母版）。
pub(super) fn parse_fill(
    parent: Node<'_, '_>,
    theme: &Theme,
    rels: &HashMap<String, (String, String)>,
    ph_clr: Option<Rgba>,
) -> Option<FillPaint> {
    if child(parent, "noFill").is_some() {
        return Some(FillPaint::None);
    }
    if let Some(solid) = child(parent, "solidFill") {
        return theme.resolve_color(solid, ph_clr).map(FillPaint::Solid);
    }
    if let Some(grad) = child(parent, "gradFill") {
        let mut stops: Vec<(f32, Rgba)> = child(grad, "gsLst")
            .into_iter()
            .flat_map(|lst| lst.children())
            .filter(|n| n.tag_name().name() == "gs")
            .filter_map(|gs| {
                let pos = attr(gs, "pos")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(0.0)
                    / 100_000.0;
                let color = theme.resolve_color(gs, ph_clr)?;
                Some((pos.clamp(0.0, 1.0), color))
            })
            .collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        if stops.is_empty() {
            return None;
        }
        if child(grad, "path").is_some() {
            return Some(FillPaint::RadialGradient { stops });
        }
        let angle_deg = child(grad, "lin")
            .and_then(|lin| attr(lin, "ang")?.parse::<f32>().ok())
            .map(|a| a / 60_000.0)
            .unwrap_or(0.0);
        return Some(FillPaint::LinearGradient { angle_deg, stops });
    }
    if let Some(blip_fill) = child(parent, "blipFill") {
        let embed = child(blip_fill, "blip").and_then(|b| rel_attr(b, "embed"))?;
        let (_, path) = rels.get(embed)?;
        if path.contains("://") {
            return None;
        }
        let crop = parse_src_rect(child(blip_fill, "srcRect"));
        return Some(FillPaint::Image {
            path: path.clone(),
            crop,
        });
    }
    None
}

/// 解析 `<a:srcRect l t r b/>`（1/100000 比例）。
pub(super) fn parse_src_rect(node: Option<Node<'_, '_>>) -> [f32; 4] {
    let Some(n) = node else {
        return [0.0; 4];
    };
    let frac = |name| {
        attr(n, name)
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| (v / 100_000.0).clamp(0.0, 0.49))
            .unwrap_or(0.0)
    };
    [frac("l"), frac("t"), frac("r"), frac("b")]
}

/// 从 `<a:ln>` 解析描边；`<a:noFill/>` 时返回 `Some(None)` 表示显式无描边。
pub(super) fn parse_stroke(
    sp_pr: Node<'_, '_>,
    theme: &Theme,
    ph_clr: Option<Rgba>,
) -> Option<Option<StrokePaint>> {
    let ln = child(sp_pr, "ln")?;
    if child(ln, "noFill").is_some() {
        return Some(None);
    }
    let color = child(ln, "solidFill")
        .and_then(|sf| theme.resolve_color(sf, ph_clr))
        .or_else(|| {
            child(ln, "gradFill")
                .and_then(|g| child(g, "gsLst"))
                .and_then(|lst| lst.children().find(|n| n.tag_name().name() == "gs"))
                .and_then(|gs| theme.resolve_color(gs, ph_clr))
        })?;
    let width_pt = attr(ln, "w")
        .and_then(|w| w.parse::<f32>().ok())
        .map(|emu| (emu / EMU_PER_PT).max(0.5))
        .unwrap_or(0.75);
    let dash = child(ln, "prstDash")
        .and_then(|d| attr(d, "val"))
        .and_then(|val| match val {
            "dot" | "sysDot" => Some("2,2"),
            "dash" | "sysDash" => Some("6,3"),
            "lgDash" => Some("10,4"),
            "dashDot" | "sysDashDot" => Some("6,2,2,2"),
            "lgDashDot" => Some("10,3,2,3"),
            _ => None,
        });
    let has_arrow = |tag: &str| {
        child(ln, tag)
            .and_then(|e| attr(e, "type"))
            .is_some_and(|t| t != "none")
    };
    Some(Some(StrokePaint {
        color,
        width_pt,
        dash,
        head_arrow: has_arrow("headEnd"),
        tail_arrow: has_arrow("tailEnd"),
    }))
}

/// 解析 `<p:bg>` 背景填充（支持 `<p:bgPr>` 与 `<p:bgRef>`）。
pub(super) fn parse_background(
    c_sld: Node<'_, '_>,
    theme: &Theme,
    rels: &HashMap<String, (String, String)>,
) -> Option<FillPaint> {
    let bg = child(c_sld, "bg")?;
    if let Some(bg_pr) = child(bg, "bgPr") {
        return parse_fill(bg_pr, theme, rels, None);
    }
    if let Some(bg_ref) = child(bg, "bgRef") {
        let color = theme.resolve_color(bg_ref, None)?;
        return Some(FillPaint::Solid(color));
    }
    None
}

/// 图形矩形与变换（点为单位，左上角原点）。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct BoxTransform {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    /// 顺时针旋转角度（度）。
    pub(super) rot_deg: f32,
    pub(super) flip_h: bool,
    pub(super) flip_v: bool,
}

impl BoxTransform {
    /// 读取 `<a:xfrm>`。
    pub(super) fn parse(xfrm: Node<'_, '_>) -> Option<BoxTransform> {
        let off = child(xfrm, "off")?;
        let ext = child(xfrm, "ext")?;
        let x = attr(off, "x")?.parse::<f32>().ok()? / EMU_PER_PT;
        let y = attr(off, "y")?.parse::<f32>().ok()? / EMU_PER_PT;
        let w = attr(ext, "cx")?.parse::<f32>().ok()? / EMU_PER_PT;
        let h = attr(ext, "cy")?.parse::<f32>().ok()? / EMU_PER_PT;
        if !w.is_finite() || !h.is_finite() || w < 0.0 || h < 0.0 {
            return None;
        }
        let rot_deg = attr(xfrm, "rot")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|r| r / 60_000.0)
            .unwrap_or(0.0);
        let flip_h = matches!(attr(xfrm, "flipH"), Some("1" | "true"));
        let flip_v = matches!(attr(xfrm, "flipV"), Some("1" | "true"));
        Some(BoxTransform {
            x,
            y,
            w,
            h,
            rot_deg,
            flip_h,
            flip_v,
        })
    }
}

/// 段落与文字级别的继承样式（来自 `lstStyle`、`txStyles`、`defaultTextStyle`）。
#[derive(Debug, Clone, Default)]
pub(super) struct LevelStyle {
    pub(super) font_size_pt: Option<f32>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) color: Option<Rgba>,
    pub(super) font_family: Option<String>,
    pub(super) align: Option<Align>,
    pub(super) bullet: Option<BulletSpec>,
    pub(super) mar_l_pt: Option<f32>,
    pub(super) indent_pt: Option<f32>,
}

impl LevelStyle {
    /// 用更具体的覆盖层 `over` 覆盖缺失字段。
    pub(super) fn merge(&self, over: &LevelStyle) -> LevelStyle {
        LevelStyle {
            font_size_pt: over.font_size_pt.or(self.font_size_pt),
            bold: over.bold.or(self.bold),
            italic: over.italic.or(self.italic),
            color: over.color.or(self.color),
            font_family: over
                .font_family
                .clone()
                .or_else(|| self.font_family.clone()),
            align: over.align.or(self.align),
            bullet: over.bullet.clone().or_else(|| self.bullet.clone()),
            mar_l_pt: over.mar_l_pt.or(self.mar_l_pt),
            indent_pt: over.indent_pt.or(self.indent_pt),
        }
    }
}

/// 水平对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Align {
    Left,
    Center,
    Right,
}

/// 项目符号或编号定义。
#[derive(Debug, Clone)]
pub(super) enum BulletSpec {
    None,
    Char(String),
    AutoNum { start: u32 },
}

/// 读取 `<a:pPr>` 或 `<a:lvlNpPr>` 的段落默认样式。
pub(super) fn parse_level_style(ppr: Node<'_, '_>, theme: &Theme) -> LevelStyle {
    let mut style = LevelStyle {
        align: attr(ppr, "algn").and_then(|a| match a {
            "ctr" => Some(Align::Center),
            "r" => Some(Align::Right),
            "l" | "just" => Some(Align::Left),
            _ => None,
        }),
        mar_l_pt: attr(ppr, "marL")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|emu| (emu / EMU_PER_PT).max(0.0)),
        indent_pt: attr(ppr, "indent")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|emu| emu / EMU_PER_PT),
        bullet: if child(ppr, "buNone").is_some() {
            Some(BulletSpec::None)
        } else if let Some(auto) = child(ppr, "buAutoNum") {
            let start = attr(auto, "startAt")
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(1);
            Some(BulletSpec::AutoNum { start })
        } else if let Some(bu) = child(ppr, "buChar") {
            let ch = attr(bu, "char").unwrap_or("•");
            // PowerPoint 常用 Wingdings/Symbol 私用区字符当圆点，统一映射为标准圆点避免豆腐块。
            let normalized = if ch.chars().any(|c| ('\u{F000}'..='\u{F8FF}').contains(&c)) {
                "•"
            } else {
                ch
            };
            Some(BulletSpec::Char(normalized.to_owned()))
        } else {
            None
        },
        ..LevelStyle::default()
    };
    if let Some(def_rpr) = child(ppr, "defRPr") {
        if let Some(sz) = attr(def_rpr, "sz").and_then(|v| v.parse::<f32>().ok())
            && sz > 0.0
        {
            style.font_size_pt = Some(sz / 100.0);
        }
        if let Some(b) = attr(def_rpr, "b") {
            style.bold = Some(matches!(b, "1" | "true"));
        }
        if let Some(i) = attr(def_rpr, "i") {
            style.italic = Some(matches!(i, "1" | "true"));
        }
        if let Some(sf) = child(def_rpr, "solidFill") {
            style.color = theme.resolve_color(sf, None);
        }
        style.font_family = child(def_rpr, "latin")
            .or_else(|| child(def_rpr, "ea"))
            .and_then(|n| attr(n, "typeface"))
            .filter(|f| !f.is_empty())
            .map(str::to_owned);
    }
    style
}

/// 从 `<a:lstStyle>`、`<p:titleStyle>` 等列表样式容器读取 9 级默认样式。
pub(super) fn parse_list_styles(container: Node<'_, '_>, theme: &Theme) -> [LevelStyle; LEVELS] {
    let mut levels: [LevelStyle; LEVELS] = std::array::from_fn(|_| LevelStyle::default());
    if let Some(def_ppr) = child(container, "defPPr") {
        let base = parse_level_style(def_ppr, theme);
        for level in &mut levels {
            *level = base.clone();
        }
    }
    for (i, level) in levels.iter_mut().enumerate() {
        let tag = format!("lvl{}pPr", i + 1);
        if let Some(ppr) = child(container, &tag) {
            *level = level.merge(&parse_level_style(ppr, theme));
        }
    }
    levels
}

/// 占位符的匹配键：`(type, idx)`。
#[derive(Debug, Clone, Default)]
pub(super) struct PlaceholderDef {
    pub(super) kind: Option<String>,
    pub(super) idx: Option<String>,
    pub(super) xfrm: Option<BoxTransform>,
    pub(super) levels: [LevelStyle; LEVELS],
    pub(super) anchor: Option<String>,
}

/// 读取 `<p:sp>` 中的占位符键 `(type, idx)`；不是占位符时返回 `None`。
pub(super) fn placeholder_key<'a>(sp: Node<'a, '_>) -> Option<(Option<&'a str>, Option<&'a str>)> {
    let ph = child(sp, "nvSpPr")
        .and_then(|nv| child(nv, "nvPr"))
        .and_then(|pr| child(pr, "ph"))?;
    Some((attr(ph, "type"), attr(ph, "idx")))
}

/// 从 `slideMaster` 或 `slideLayout` 的 `<p:spTree>` 中收集全部占位符的几何与文本默认样式。
pub(super) fn collect_placeholders(doc: &Document<'_>, theme: &Theme) -> Vec<PlaceholderDef> {
    let Some(sp_tree) = child(doc.root_element(), "cSld").and_then(|c| child(c, "spTree")) else {
        return Vec::new();
    };
    let mut defs = Vec::new();
    for sp in sp_tree.children().filter(|n| n.tag_name().name() == "sp") {
        let Some((kind, idx)) = placeholder_key(sp) else {
            continue;
        };
        let xfrm = child(sp, "spPr")
            .and_then(|pr| child(pr, "xfrm"))
            .and_then(BoxTransform::parse);
        let levels = child(sp, "txBody")
            .and_then(|tb| child(tb, "lstStyle"))
            .map(|ls| parse_list_styles(ls, theme))
            .unwrap_or_else(|| std::array::from_fn(|_| LevelStyle::default()));
        let anchor = child(sp, "txBody")
            .and_then(|tb| child(tb, "bodyPr"))
            .and_then(|bp| attr(bp, "anchor"))
            .map(str::to_owned);
        defs.push(PlaceholderDef {
            kind: kind.map(str::to_owned),
            idx: idx.map(str::to_owned),
            xfrm,
            levels,
            anchor,
        });
    }
    defs
}

/// 按 OOXML 规则在占位符列表中查找匹配项：优先同时匹配 `idx`，再按 `type` 匹配（`ctrTitle` 回退 `title`）。
pub(super) fn find_placeholder<'a>(
    defs: &'a [PlaceholderDef],
    kind: Option<&str>,
    idx: Option<&str>,
) -> Option<&'a PlaceholderDef> {
    if let Some(i) = idx
        && let Some(found) = defs.iter().find(|d| d.idx.as_deref() == Some(i))
    {
        return Some(found);
    }
    if let Some(k) = kind {
        if let Some(found) = defs.iter().find(|d| d.kind.as_deref() == Some(k)) {
            return Some(found);
        }
        if k == "ctrTitle"
            && let Some(found) = defs.iter().find(|d| d.kind.as_deref() == Some("title"))
        {
            return Some(found);
        }
        if matches!(k, "subTitle" | "obj")
            && let Some(found) = defs.iter().find(|d| d.kind.as_deref() == Some("body"))
        {
            return Some(found);
        }
    }
    // 未指定 type 的占位符通常是 body
    if kind.is_none() {
        return defs
            .iter()
            .find(|d| d.kind.as_deref() == Some("body") || d.kind.is_none());
    }
    None
}

/// 母版 `<p:txStyles>` 的三组默认文本样式。
pub(super) struct MasterTxStyles {
    pub(super) title: [LevelStyle; LEVELS],
    pub(super) body: [LevelStyle; LEVELS],
    pub(super) other: [LevelStyle; LEVELS],
}

impl Default for MasterTxStyles {
    fn default() -> Self {
        Self {
            title: std::array::from_fn(|_| LevelStyle::default()),
            body: std::array::from_fn(|_| LevelStyle::default()),
            other: std::array::from_fn(|_| LevelStyle::default()),
        }
    }
}

impl MasterTxStyles {
    pub(super) fn parse(master_doc: &Document<'_>, theme: &Theme) -> Self {
        let Some(tx) = child(master_doc.root_element(), "txStyles") else {
            return Self::default();
        };
        let load = |tag| {
            child(tx, tag)
                .map(|n| parse_list_styles(n, theme))
                .unwrap_or_else(|| std::array::from_fn(|_| LevelStyle::default()))
        };
        Self {
            title: load("titleStyle"),
            body: load("bodyStyle"),
            other: load("otherStyle"),
        }
    }
}

/// 将 24 位 RGB 转为不透明 RGBA。
fn rgb_hex(hex: u32) -> Rgba {
    [
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
        255,
    ]
}

/// 解析 6 位十六进制 RGB 字符串为不透明 RGBA。
fn parse_hex_rgb(s: &str) -> Option<Rgba> {
    let [r, g, b] = ooxml_hex_rgb(s)?;
    Some([r, g, b, 255])
}

/// 应用 OOXML 颜色修饰子元素（`alpha`、`tint`、`shade`、`lumMod`、`lumOff`、`satMod`、`satOff`）。
fn apply_color_transforms(mut rgba: Rgba, node: Node<'_, '_>) -> Rgba {
    let mut r = f32::from(rgba[0]) / 255.0;
    let mut g = f32::from(rgba[1]) / 255.0;
    let mut b = f32::from(rgba[2]) / 255.0;
    let mut a = f32::from(rgba[3]) / 255.0;

    for mod_node in node.children().filter(Node::is_element) {
        let Some(val) = attr(mod_node, "val").and_then(|v| v.parse::<f32>().ok()) else {
            continue;
        };
        let f = val / 100_000.0;
        match mod_node.tag_name().name() {
            "alpha" => a = f.clamp(0.0, 1.0),
            "alphaMod" => a = (a * f).clamp(0.0, 1.0),
            "alphaOff" => a = (a + f).clamp(0.0, 1.0),
            "tint" => {
                r = r * f + (1.0 - f);
                g = g * f + (1.0 - f);
                b = b * f + (1.0 - f);
            }
            "shade" => {
                r *= f;
                g *= f;
                b *= f;
            }
            "lumMod" => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                (r, g, b) = hsl_to_rgb(h, s, (l * f).clamp(0.0, 1.0));
            }
            "lumOff" => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                (r, g, b) = hsl_to_rgb(h, s, (l + f).clamp(0.0, 1.0));
            }
            "satMod" => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                (r, g, b) = hsl_to_rgb(h, (s * f).clamp(0.0, 1.0), l);
            }
            "satOff" => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                (r, g, b) = hsl_to_rgb(h, (s + f).clamp(0.0, 1.0), l);
            }
            _ => {}
        }
    }
    rgba[0] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[2] = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if (max - r).abs() < 1e-6 {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if (max - g).abs() < 1e-6 {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s < 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0))
}

/// 常用 OOXML 预设颜色名。
fn preset_color(name: &str) -> Option<Rgba> {
    let hex = match name {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        "gray" | "grey" => 0x808080,
        "ltGray" | "lightGray" | "silver" => 0xD3D3D3,
        "dkGray" | "darkGray" => 0xA9A9A9,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "cyan" | "aqua" => 0x00FFFF,
        "magenta" | "fuchsia" => 0xFF00FF,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "lime" => 0x00FF00,
        "brown" => 0xA52A2A,
        "pink" => 0xFFC0CB,
        "gold" => 0xFFD700,
        _ => return None,
    };
    Some(rgb_hex(hex))
}

/// 将 RGBA 格式化为 SVG 颜色属性和可选透明度属性。
pub(super) fn svg_rgba(c: Rgba) -> (String, Option<f32>) {
    let hex = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let alpha = (c[3] < 255).then(|| f32::from(c[3]) / 255.0);
    (hex, alpha)
}

/// 根据背景色亮度返回对比度足够的默认文字色（深色底用白字，浅色底用深灰/黑字）。
pub(super) fn contrast_text(bg: Rgba) -> Rgba {
    let lum = 0.2126 * f32::from(bg[0]) + 0.7152 * f32::from(bg[1]) + 0.0722 * f32::from(bg[2]);
    if lum < 128.0 {
        [255, 255, 255, 255]
    } else {
        [30, 30, 34, 255]
    }
}
