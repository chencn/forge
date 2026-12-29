//! PPTX 矢量图表渲染（饼图/圆环图、柱状图、折线图）。

use std::fmt::Write as _;

use crate::convert::html_attr;
use crate::ooxml::ChartData;

use super::super::theme::{BoxTransform, Rgba, contrast_text, svg_rgba};
use super::{SvgBuilder, blend_rgba, escape_xml};

impl SvgBuilder<'_> {
    /// 在 `xfrm` 区域内用主题配色绘制矢量图表（饼图/圆环图、柱状图、折线图）。
    pub(super) fn draw_chart(&mut self, data: &ChartData, xfrm: BoxTransform, slide_bg: Rgba) {
        if xfrm.w < 40.0 || xfrm.h < 40.0 {
            return;
        }
        let text_color = contrast_text(slide_bg);
        let (text_hex, _) = svg_rgba(text_color);
        let grid_color = blend_rgba(text_color, slide_bg, 0.16);
        let (grid_hex, _) = svg_rgba(grid_color);
        let families = self.theme.font_families(None, false);
        let family_attr = html_attr(&families.join(", "));

        let clip_id = self.alloc_id("ch");
        let _ = write!(
            self.defs,
            "<clipPath id=\"{clip_id}\"><rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\"/></clipPath>",
            xfrm.x, xfrm.y, xfrm.w, xfrm.h
        );
        let _ = write!(self.body, "<g clip-path=\"url(#{clip_id})\">");

        let mut top = xfrm.y + 8.0;
        if !data.title.is_empty() {
            let title_size = (xfrm.h * 0.065).clamp(11.0, 16.0);
            let _ = write!(
                self.body,
                "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"middle\" font-family=\"{family_attr}\" font-size=\"{title_size:.1}\" font-weight=\"700\" fill=\"{text_hex}\">{}</text>",
                xfrm.x + xfrm.w * 0.5,
                top + title_size,
                escape_xml(&data.title)
            );
            top += title_size + 10.0;
        }

        let is_pie = matches!(
            data.kind.as_str(),
            "pieChart" | "pie3DChart" | "doughnutChart"
        );
        if is_pie && let Some(first) = data.series.first() {
            let values: Vec<f64> = first
                .values
                .iter()
                .map(|v| v.trim().parse::<f64>().unwrap_or(0.0).max(0.0))
                .collect();
            let sum: f64 = values.iter().sum();
            if sum > 0.0 {
                let avail_h = (xfrm.y + xfrm.h - top - 28.0).max(20.0);
                let radius = (xfrm.w.min(avail_h) * 0.42).max(12.0);
                let cx = xfrm.x + xfrm.w * 0.36;
                let cy = top + avail_h * 0.52;
                let mut angle = -std::f64::consts::FRAC_PI_2;
                for (i, &val) in values.iter().enumerate() {
                    if val <= 0.0 {
                        continue;
                    }
                    let sweep = (val / sum) * std::f64::consts::TAU;
                    let (hex, _) = svg_rgba(self.theme.accent(i));
                    if sweep >= std::f64::consts::TAU - 1e-4 {
                        let _ = write!(
                            self.body,
                            "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{radius:.2}\" fill=\"{hex}\"/>"
                        );
                    } else {
                        let end = angle + sweep;
                        let x1 = cx + radius * angle.cos() as f32;
                        let y1 = cy + radius * angle.sin() as f32;
                        let x2 = cx + radius * end.cos() as f32;
                        let y2 = cy + radius * end.sin() as f32;
                        let large = if sweep > std::f64::consts::PI { 1 } else { 0 };
                        let _ = write!(
                            self.body,
                            "<path d=\"M {cx:.2} {cy:.2} L {x1:.2} {y1:.2} A {radius:.2} {radius:.2} 0 {large} 1 {x2:.2} {y2:.2} Z\" fill=\"{hex}\" stroke=\"#ffffff\" stroke-width=\"1\"/>"
                        );
                    }
                    angle += sweep;
                }
                if data.kind == "doughnutChart" {
                    let (bg_hex, _) = svg_rgba(slide_bg);
                    let _ = write!(
                        self.body,
                        "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{:.2}\" fill=\"{bg_hex}\"/>",
                        radius * 0.52
                    );
                }
                // 右侧图例
                let lx = xfrm.x + xfrm.w * 0.66;
                let legend_size = 9.5f32;
                let step = (avail_h / values.len().max(1) as f32).clamp(13.0, 20.0);
                let mut ly = top + 12.0;
                for (i, &val) in values.iter().enumerate().take(8) {
                    let (hex, _) = svg_rgba(self.theme.accent(i));
                    let cat = first
                        .categories
                        .get(i)
                        .map_or_else(|| format!("{}", i + 1), Clone::clone);
                    let pct = (val / sum * 100.0).round() as i64;
                    let label = format!("{cat} ({pct}%)");
                    let _ = write!(
                        self.body,
                        "<rect x=\"{lx:.2}\" y=\"{:.2}\" width=\"8\" height=\"8\" rx=\"1.5\" fill=\"{hex}\"/><text x=\"{:.2}\" y=\"{:.2}\" font-family=\"{family_attr}\" font-size=\"{legend_size}\" fill=\"{text_hex}\">{}</text>",
                        ly - 7.5,
                        lx + 12.0,
                        ly,
                        escape_xml(&label)
                    );
                    ly += step;
                }
            }
            self.body.push_str("</g>");
            return;
        }

        // 柱状图 / 折线图 / 面积图。
        let categories = data
            .series
            .first()
            .map_or(&[][..], |s| s.categories.as_slice());
        let cat_count = categories.len().max(
            data.series
                .iter()
                .map(|s| s.values.len())
                .max()
                .unwrap_or(0),
        );
        if cat_count == 0 || data.series.is_empty() {
            self.body.push_str("</g>");
            return;
        }
        let parsed_series: Vec<Vec<f64>> = data
            .series
            .iter()
            .map(|s| {
                s.values
                    .iter()
                    .map(|v| v.trim().parse::<f64>().unwrap_or(0.0))
                    .collect()
            })
            .collect();
        let max_val = parsed_series
            .iter()
            .flatten()
            .copied()
            .fold(0.0f64, f64::max)
            .max(1.0);

        let plot_x = xfrm.x + 38.0;
        let plot_y = top + 6.0;
        let plot_w = (xfrm.w - 50.0).max(20.0);
        let plot_h = (xfrm.y + xfrm.h - plot_y - 34.0).max(20.0);

        // 水平网格线 + Y 轴刻度。
        for step in 0..=4 {
            let frac = step as f32 / 4.0;
            let y = plot_y + plot_h * (1.0 - frac);
            let _ = write!(
                self.body,
                "<line x1=\"{plot_x:.2}\" y1=\"{y:.2}\" x2=\"{:.2}\" y2=\"{y:.2}\" stroke=\"{grid_hex}\" stroke-width=\"0.75\"/>",
                plot_x + plot_w
            );
            let val_label = format_axis_number(max_val * f64::from(frac));
            let _ = write!(
                self.body,
                "<text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"end\" font-family=\"{family_attr}\" font-size=\"8.5\" fill=\"{text_hex}\" fill-opacity=\"0.75\">{}</text>",
                plot_x - 5.0,
                y + 3.0,
                escape_xml(&val_label)
            );
        }

        let group_w = plot_w / cat_count as f32;
        let is_line = matches!(
            data.kind.as_str(),
            "lineChart" | "areaChart" | "scatterChart"
        );
        if is_line {
            for (si, vals) in parsed_series.iter().enumerate() {
                let (hex, _) = svg_rgba(self.theme.accent(si));
                let mut pts = String::new();
                for (ci, &v) in vals.iter().enumerate().take(cat_count) {
                    let px = plot_x + (ci as f32 + 0.5) * group_w;
                    let py = plot_y + plot_h * (1.0 - (v.max(0.0) / max_val) as f32);
                    let _ = write!(pts, "{px:.2},{py:.2} ");
                }
                if !pts.is_empty() {
                    let _ = write!(
                        self.body,
                        "<polyline points=\"{}\" fill=\"none\" stroke=\"{hex}\" stroke-width=\"2\"/>",
                        pts.trim()
                    );
                    for (ci, &v) in vals.iter().enumerate().take(cat_count) {
                        let px = plot_x + (ci as f32 + 0.5) * group_w;
                        let py = plot_y + plot_h * (1.0 - (v.max(0.0) / max_val) as f32);
                        let _ = write!(
                            self.body,
                            "<circle cx=\"{px:.2}\" cy=\"{py:.2}\" r=\"2.8\" fill=\"{hex}\"/>"
                        );
                    }
                }
            }
        } else {
            let s_count = parsed_series.len().max(1);
            let pad = group_w * 0.16;
            let bar_w = ((group_w - pad * 2.0) / s_count as f32).max(2.0);
            for (si, vals) in parsed_series.iter().enumerate() {
                let (hex, _) = svg_rgba(self.theme.accent(si));
                for (ci, &v) in vals.iter().enumerate().take(cat_count) {
                    let bh = (plot_h * (v.max(0.0) / max_val) as f32).max(0.5);
                    let bx = plot_x + ci as f32 * group_w + pad + si as f32 * bar_w;
                    let by = plot_y + plot_h - bh;
                    let _ = write!(
                        self.body,
                        "<rect x=\"{bx:.2}\" y=\"{by:.2}\" width=\"{:.2}\" height=\"{bh:.2}\" rx=\"1\" fill=\"{hex}\"/>",
                        (bar_w - 1.5).max(1.5)
                    );
                }
            }
        }

        // X 轴分类标签。
        let label_step = (cat_count / 10).max(1);
        for (ci, cat) in categories.iter().enumerate().step_by(label_step) {
            let lx = plot_x + (ci as f32 + 0.5) * group_w;
            let ly = plot_y + plot_h + 13.0;
            let _ = write!(
                self.body,
                "<text x=\"{lx:.2}\" y=\"{ly:.2}\" text-anchor=\"middle\" font-family=\"{family_attr}\" font-size=\"8.5\" fill=\"{text_hex}\" fill-opacity=\"0.85\">{}</text>",
                escape_xml(cat)
            );
        }

        // 底部图例（多系列时显示）。
        if data.series.len() > 1 {
            let ly = plot_y + plot_h + 27.0;
            let mut lx = plot_x;
            for (si, s) in data.series.iter().enumerate().take(6) {
                let (hex, _) = svg_rgba(self.theme.accent(si));
                let name = s
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("Series {}", si + 1));
                let _ = write!(
                    self.body,
                    "<rect x=\"{lx:.2}\" y=\"{:.2}\" width=\"7\" height=\"7\" rx=\"1\" fill=\"{hex}\"/><text x=\"{:.2}\" y=\"{ly:.2}\" font-family=\"{family_attr}\" font-size=\"8.5\" fill=\"{text_hex}\">{}</text>",
                    ly - 6.5,
                    lx + 10.0,
                    escape_xml(&name)
                );
                lx += 18.0 + (name.chars().count() as f32 * 6.5).min(90.0);
            }
        }
        self.body.push_str("</g>");
    }
}

fn format_axis_number(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}
