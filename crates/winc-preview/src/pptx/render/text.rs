//! PPTX 文本框精确排版：真实字形宽度测量、中英混排自动换行、项目符号/编号与防溢出。

use std::fmt::Write as _;

use roxmltree::Node;

use crate::convert::html_attr;
use crate::ooxml::{attr, child};
use crate::svg::Glyphs;

use super::super::theme::{
    Align, BulletSpec, EMU_PER_PT, LEVELS, LevelStyle, Rgba, parse_level_style, svg_rgba,
};
use super::{SvgBuilder, escape_xml};

impl SvgBuilder<'_> {
    /// 精确排版 `<p:txBody>`：用真实字形宽度自动换行、支持项目符号/编号、垂直对齐、自动缩字防溢出与裁剪。
    pub(super) fn draw_text_body(&mut self, tx_body: Node<'_, '_>, opts: &TextBoxOptions<'_>) {
        let body_pr = child(tx_body, "bodyPr");
        let inset = |name: &str, def: f32| {
            body_pr
                .and_then(|bp| attr(bp, name)?.parse::<f32>().ok())
                .map(|emu| (emu / EMU_PER_PT).max(0.0))
                .unwrap_or(def)
        };
        let l_ins = inset("lIns", opts.default_insets.0);
        let t_ins = inset("tIns", opts.default_insets.1);
        let r_ins = inset("rIns", opts.default_insets.2);
        let b_ins = inset("bIns", opts.default_insets.3);
        let inner_x = opts.x + l_ins;
        let inner_y = opts.y + t_ins;
        let inner_w = (opts.w - l_ins - r_ins).max(8.0);
        let inner_h = (opts.h - t_ins - b_ins).max(8.0);

        let wrap = body_pr.and_then(|bp| attr(bp, "wrap")) != Some("none");
        let sp_autofit = body_pr.is_some_and(|bp| child(bp, "spAutoFit").is_some());
        let explicit_scale = body_pr
            .and_then(|bp| child(bp, "normAutofit"))
            .and_then(|af| attr(af, "fontScale")?.parse::<f32>().ok())
            .map(|v| (v / 100_000.0).clamp(0.4, 1.0))
            .unwrap_or(1.0);
        let anchor = body_pr
            .and_then(|bp| attr(bp, "anchor"))
            .or(opts.inherited_anchor)
            .unwrap_or(if opts.default_center { "ctr" } else { "t" });

        let raw_paragraphs = self.collect_paragraphs(tx_body, opts);
        if raw_paragraphs.is_empty() {
            return;
        }

        // 先按声明字号排版；`<a:spAutoFit/>` 允许文本框按内容撑开，仅在固定高度盒内才自动缩字防溢出。
        let mut scale = explicit_scale;
        let mut laid = layout_paragraphs(&raw_paragraphs, inner_w, wrap, scale, self.glyphs);
        let max_fit_h = if sp_autofit {
            (self.slide_h - inner_y - 2.0).max(inner_h)
        } else {
            inner_h
        };
        if wrap && laid.total_height > max_fit_h * 1.04 && laid.total_height > 1.0 {
            let ratio = (max_fit_h / laid.total_height).sqrt().clamp(0.55, 0.96);
            scale *= ratio;
            laid = layout_paragraphs(&raw_paragraphs, inner_w, wrap, scale, self.glyphs);
            if scale > 0.50 && laid.total_height > max_fit_h * 1.04 {
                scale = (scale * (max_fit_h / laid.total_height)).clamp(0.50, scale);
                laid = layout_paragraphs(&raw_paragraphs, inner_w, wrap, scale, self.glyphs);
            }
        }
        if laid.lines.is_empty() {
            return;
        }

        let start_y = match anchor {
            "ctr" => inner_y + ((inner_h - laid.total_height) * 0.5).max(0.0),
            "b" => inner_y + (inner_h - laid.total_height).max(0.0),
            _ => inner_y,
        };

        // 固定大小的换行文本框套裁剪框防越界；`<a:spAutoFit/>` 与无换行短文本不裁剪底/右边避免截断。
        let clip_id = if wrap && !sp_autofit {
            let id = self.alloc_id("tc");
            let pad = 2.0;
            let _ = write!(
                self.defs,
                "<clipPath id=\"{id}\"><rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\"/></clipPath>",
                opts.x - pad,
                opts.y - pad,
                opts.w + pad * 2.0,
                opts.h + pad * 2.0
            );
            let _ = write!(self.body, "<g clip-path=\"url(#{id})\">");
            Some(id)
        } else {
            None
        };

        for line in &laid.lines {
            let baseline_y = start_y + line.baseline_y;
            let avail = (inner_w - line.left_margin).max(1.0);
            let mut x = match line.align {
                Align::Center => inner_x + line.left_margin + (avail - line.width) * 0.5,
                Align::Right => inner_x + inner_w - line.width,
                Align::Left => inner_x + line.left_margin,
            };
            if let Some(bullet) = &line.bullet {
                let bx = inner_x + (line.left_margin - bullet.offset).max(0.0);
                let (hex, alpha) = svg_rgba(bullet.color);
                let op = alpha.map_or(String::new(), |a| format!(" fill-opacity=\"{a:.3}\""));
                let _ = write!(
                    self.body,
                    "<text x=\"{bx:.2}\" y=\"{baseline_y:.2}\" font-family=\"{}\" font-size=\"{:.2}\" fill=\"{hex}\"{op}>{}</text>",
                    html_attr(&bullet.families.join(", ")),
                    bullet.size_pt,
                    escape_xml(&bullet.text)
                );
            }
            for seg in &line.segments {
                let (hex, alpha) = svg_rgba(seg.color);
                let op = alpha.map_or(String::new(), |a| format!(" fill-opacity=\"{a:.3}\""));
                let weight = if seg.bold { 700 } else { 400 };
                let style = if seg.italic {
                    " font-style=\"italic\""
                } else {
                    ""
                };
                let ls = if seg.letter_spacing.abs() > 0.05 {
                    format!(" letter-spacing=\"{:.2}\"", seg.letter_spacing)
                } else {
                    String::new()
                };
                let y = baseline_y + seg.baseline_shift;
                let _ = write!(
                    self.body,
                    "<text x=\"{x:.2}\" y=\"{y:.2}\" font-family=\"{}\" font-size=\"{:.2}\" font-weight=\"{weight}\"{style}{ls} fill=\"{hex}\"{op}>{}</text>",
                    html_attr(&seg.families.join(", ")),
                    seg.size_pt,
                    escape_xml(&seg.text)
                );
                if seg.underline {
                    let uy = y + seg.size_pt * 0.12;
                    let lw = (seg.size_pt * 0.06).max(0.6);
                    let _ = write!(
                        self.body,
                        "<line x1=\"{x:.2}\" y1=\"{uy:.2}\" x2=\"{:.2}\" y2=\"{uy:.2}\" stroke=\"{hex}\" stroke-width=\"{lw:.2}\"/>",
                        x + seg.width
                    );
                }
                if seg.strike {
                    let sy = y - seg.size_pt * 0.28;
                    let lw = (seg.size_pt * 0.06).max(0.6);
                    let _ = write!(
                        self.body,
                        "<line x1=\"{x:.2}\" y1=\"{sy:.2}\" x2=\"{:.2}\" y2=\"{sy:.2}\" stroke=\"{hex}\" stroke-width=\"{lw:.2}\"/>",
                        x + seg.width
                    );
                }
                x += seg.width;
            }
        }

        if clip_id.is_some() {
            self.body.push_str("</g>");
        }
    }

    /// 收集 `<p:txBody>` 中的所有段落及其继承后的完整样式。
    fn collect_paragraphs(
        &self,
        tx_body: Node<'_, '_>,
        opts: &TextBoxOptions<'_>,
    ) -> Vec<StyledParagraph> {
        let p_nodes: Vec<Node<'_, '_>> = tx_body
            .children()
            .filter(|n| n.tag_name().name() == "p")
            .collect();
        let mut auto_counters = [0u32; LEVELS];
        let mut out = Vec::new();
        let non_empty_total = p_nodes
            .iter()
            .filter(|&&p| {
                p.children().any(|n| {
                    matches!(n.tag_name().name(), "r" | "fld")
                        && child(n, "t")
                            .and_then(|t| t.text())
                            .is_some_and(|s| !s.trim().is_empty())
                })
            })
            .count();

        for p in p_nodes {
            let ppr = child(p, "pPr");
            let lvl = ppr
                .and_then(|pr| attr(pr, "lvl")?.parse::<usize>().ok())
                .unwrap_or(0)
                .min(LEVELS - 1);
            let mut level = opts.levels[lvl].clone();
            if let Some(pr) = ppr {
                level = level.merge(&parse_level_style(pr, self.theme));
            }
            let align = level.align.unwrap_or(if opts.default_center {
                Align::Center
            } else {
                Align::Left
            });
            let base_size = level.font_size_pt.unwrap_or(opts.default_size_pt);
            let base_bold = level.bold.unwrap_or(opts.is_title);
            let base_italic = level.italic.unwrap_or(false);
            let base_color = level.color.unwrap_or(opts.default_color);
            let base_family = level.font_family.as_deref();

            let spc_bef = ppr
                .and_then(|pr| child(pr, "spcBef"))
                .and_then(|s| parse_spacing(s, base_size))
                .unwrap_or(0.0);
            let spc_aft = ppr
                .and_then(|pr| child(pr, "spcAft"))
                .and_then(|s| parse_spacing(s, base_size))
                .unwrap_or(base_size * 0.25);
            let line_mult = ppr
                .and_then(|pr| child(pr, "lnSpc"))
                .and_then(|s| {
                    child(s, "spcPct")
                        .and_then(|pct| attr(pct, "val")?.parse::<f32>().ok())
                        .map(|v| (v / 100_000.0).clamp(0.85, 2.5))
                })
                .unwrap_or(1.22);

            let mut runs = Vec::new();
            for item in p.children().filter(Node::is_element) {
                match item.tag_name().name() {
                    "r" | "fld" => {
                        let raw_opt = child(item, "t").and_then(|t| t.text());
                        let is_slide_num = item.tag_name().name() == "fld"
                            && attr(item, "type")
                                .is_some_and(|t| t.eq_ignore_ascii_case("slidenum"));
                        let text_owned = if is_slide_num
                            && matches!(raw_opt.map(str::trim), None | Some("" | "‹#›" | "#"))
                        {
                            self.slide_number.to_string()
                        } else {
                            let Some(raw) = raw_opt else {
                                continue;
                            };
                            if raw.is_empty() {
                                continue;
                            }
                            raw.to_owned()
                        };
                        let rpr = child(item, "rPr");
                        let size_pt = rpr
                            .and_then(|pr| attr(pr, "sz")?.parse::<f32>().ok())
                            .filter(|&sz| sz > 0.0)
                            .map(|sz| sz / 100.0)
                            .unwrap_or(base_size);
                        let letter_spacing_pt = rpr
                            .and_then(|pr| attr(pr, "spc")?.parse::<f32>().ok())
                            .map(|v| (v / 100.0).clamp(-size_pt * 0.2, size_pt * 2.0))
                            .unwrap_or(0.0);
                        let bold = rpr
                            .and_then(|pr| attr(pr, "b"))
                            .map(|b| matches!(b, "1" | "true"))
                            .unwrap_or(base_bold);
                        let italic = rpr
                            .and_then(|pr| attr(pr, "i"))
                            .map(|i| matches!(i, "1" | "true"))
                            .unwrap_or(base_italic);
                        let underline = rpr
                            .and_then(|pr| attr(pr, "u"))
                            .is_some_and(|u| u != "none");
                        let strike = rpr
                            .and_then(|pr| attr(pr, "strike"))
                            .is_some_and(|s| matches!(s, "sngStrike" | "dblStrike"));
                        let baseline = rpr
                            .and_then(|pr| attr(pr, "baseline")?.parse::<i32>().ok())
                            .unwrap_or(0);
                        let is_link = rpr.is_some_and(|pr| child(pr, "hlinkClick").is_some());
                        let color = rpr
                            .and_then(|pr| child(pr, "solidFill"))
                            .and_then(|sf| self.theme.resolve_color(sf, None))
                            .unwrap_or_else(|| {
                                if is_link {
                                    self.theme.scheme_color("hlink")
                                } else {
                                    base_color
                                }
                            });
                        let explicit_font = rpr
                            .and_then(|pr| child(pr, "latin").or_else(|| child(pr, "ea")))
                            .and_then(|n| attr(n, "typeface"))
                            .filter(|f| !f.is_empty())
                            .or(base_family);
                        let families = self.theme.font_families(explicit_font, opts.is_title);

                        let (eff_size, shift) = if baseline > 0 {
                            (size_pt * 0.68, -size_pt * 0.34)
                        } else if baseline < 0 {
                            (size_pt * 0.68, size_pt * 0.16)
                        } else {
                            (size_pt, 0.0)
                        };
                        runs.push(StyledRun {
                            text: text_owned,
                            size_pt: eff_size,
                            letter_spacing_pt,
                            bold,
                            italic,
                            underline: underline || is_link,
                            strike,
                            color,
                            families,
                            baseline_shift: shift,
                            line_break: false,
                        });
                    }
                    "br" => {
                        runs.push(StyledRun {
                            text: String::new(),
                            size_pt: base_size,
                            letter_spacing_pt: 0.0,
                            bold: false,
                            italic: false,
                            underline: false,
                            strike: false,
                            color: base_color,
                            families: self.theme.font_families(base_family, opts.is_title),
                            baseline_shift: 0.0,
                            line_break: true,
                        });
                    }
                    _ => {}
                }
            }

            let has_text = runs.iter().any(|r| !r.text.is_empty());
            let bullet_text = if !has_text {
                None
            } else {
                match &level.bullet {
                    Some(BulletSpec::None) => {
                        auto_counters = [0; LEVELS];
                        None
                    }
                    Some(BulletSpec::AutoNum { start }) => {
                        auto_counters[lvl] = if auto_counters[lvl] == 0 {
                            *start
                        } else {
                            auto_counters[lvl] + 1
                        };
                        for deeper in auto_counters.iter_mut().skip(lvl + 1) {
                            *deeper = 0;
                        }
                        Some(format!("{}.", auto_counters[lvl]))
                    }
                    Some(BulletSpec::Char(ch)) => Some(ch.clone()),
                    None if lvl > 0 || (opts.is_body_placeholder && non_empty_total > 1) => {
                        let ch = match lvl % 3 {
                            0 => "•",
                            1 => "◦",
                            _ => "▪",
                        };
                        Some(ch.to_owned())
                    }
                    None => None,
                }
            };

            let default_indent = if bullet_text.is_some() {
                (lvl as f32 + 1.0) * (base_size * 0.95).clamp(12.0, 22.0)
            } else {
                lvl as f32 * 16.0
            };
            let left_margin = level.mar_l_pt.unwrap_or(default_indent);
            let bullet_offset = level
                .indent_pt
                .filter(|&v| v < 0.0)
                .map(|v| (-v).min(left_margin))
                .unwrap_or((base_size * 0.85).clamp(10.0, 18.0));

            let bullet = bullet_text.map(|text| BulletDraw {
                text,
                size_pt: base_size,
                color: runs.first().map_or(base_color, |r| r.color),
                families: self.theme.font_families(base_family, opts.is_title),
                offset: bullet_offset,
            });

            out.push(StyledParagraph {
                runs,
                align,
                left_margin,
                bullet,
                spc_bef,
                spc_aft,
                line_mult,
                empty_height: base_size * 0.7,
            });
        }
        // 去掉末尾空段落避免垂直居中偏上。
        while out.last().is_some_and(|p| p.runs.is_empty()) {
            out.pop();
        }
        out
    }
}

pub(super) struct TextBoxOptions<'a> {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) levels: &'a [LevelStyle; LEVELS],
    pub(super) inherited_anchor: Option<&'a str>,
    pub(super) default_size_pt: f32,
    pub(super) default_color: Rgba,
    pub(super) is_title: bool,
    pub(super) is_body_placeholder: bool,
    pub(super) default_center: bool,
    pub(super) default_insets: (f32, f32, f32, f32),
}

struct StyledParagraph {
    runs: Vec<StyledRun>,
    align: Align,
    left_margin: f32,
    bullet: Option<BulletDraw>,
    spc_bef: f32,
    spc_aft: f32,
    line_mult: f32,
    empty_height: f32,
}

#[derive(Clone)]
struct StyledRun {
    text: String,
    size_pt: f32,
    letter_spacing_pt: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Rgba,
    families: Vec<String>,
    baseline_shift: f32,
    line_break: bool,
}

#[derive(Clone)]
struct BulletDraw {
    text: String,
    size_pt: f32,
    color: Rgba,
    families: Vec<String>,
    offset: f32,
}

struct LaidText {
    lines: Vec<LaidLine>,
    total_height: f32,
}

struct LaidLine {
    baseline_y: f32,
    width: f32,
    left_margin: f32,
    align: Align,
    bullet: Option<BulletDraw>,
    segments: Vec<LaidSegment>,
}

struct LaidSegment {
    text: String,
    width: f32,
    size_pt: f32,
    letter_spacing: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Rgba,
    families: Vec<String>,
    baseline_shift: f32,
}

/// 按真实字形宽度与字体垂直度量对段落列表执行自动换行排版。
fn layout_paragraphs(
    paragraphs: &[StyledParagraph],
    box_w: f32,
    wrap: bool,
    scale: f32,
    glyphs: &dyn Glyphs,
) -> LaidText {
    let mut lines = Vec::new();
    let mut y = 0.0f32;

    for (pi, para) in paragraphs.iter().enumerate() {
        if pi > 0 {
            y += para.spc_bef * scale;
        }
        if para.runs.is_empty() {
            y += para.empty_height * scale;
            continue;
        }
        let max_w = if wrap {
            (box_w - para.left_margin).max(12.0)
        } else {
            f32::MAX
        };
        let mut cur_segs: Vec<LaidSegment> = Vec::new();
        let mut cur_w = 0.0f32;
        let mut cur_max_size = 0.0f32;
        let mut cur_max_ascent = 0.0f32;
        let mut first_line = true;

        let mut push_line = |segs: &mut Vec<LaidSegment>,
                             width: &mut f32,
                             max_sz: &mut f32,
                             max_asc: &mut f32,
                             is_first: &mut bool| {
            let sz = (*max_sz).max(8.0);
            let ascent = if *max_asc > 0.0 { *max_asc } else { sz * 0.86 };
            let line_h = sz * para.line_mult;
            let bullet = if *is_first {
                para.bullet.clone().map(|mut b| {
                    b.size_pt *= scale;
                    b.offset *= scale;
                    b
                })
            } else {
                None
            };
            lines.push(LaidLine {
                baseline_y: y + ascent,
                width: *width,
                left_margin: para.left_margin,
                align: para.align,
                bullet,
                segments: std::mem::take(segs),
            });
            y += line_h;
            *width = 0.0;
            *max_sz = 0.0;
            *max_asc = 0.0;
            *is_first = false;
        };

        for run in &para.runs {
            if run.line_break {
                push_line(
                    &mut cur_segs,
                    &mut cur_w,
                    &mut cur_max_size,
                    &mut cur_max_ascent,
                    &mut first_line,
                );
                continue;
            }
            let size = (run.size_pt * scale).max(6.0);
            let ls = run.letter_spacing_pt * scale;
            let weight = if run.bold { 700 } else { 400 };
            let run_ascent = glyphs
                .metrics(&run.families, weight, run.italic)
                .ascent
                .clamp(0.72, 1.05)
                * size;
            for token in tokenize_for_wrap(&run.text) {
                let mut tok_w =
                    measure_text(token, &run.families, weight, run.italic, size, ls, glyphs);
                if wrap && cur_w > 0.0 && cur_w + tok_w > max_w {
                    // 避免行首残留前导空格。
                    if token.trim().is_empty() {
                        continue;
                    }
                    push_line(
                        &mut cur_segs,
                        &mut cur_w,
                        &mut cur_max_size,
                        &mut cur_max_ascent,
                        &mut first_line,
                    );
                }
                // 超长无空格英文词按字符硬折行，避免撑破文本框。
                if wrap && cur_w == 0.0 && tok_w > max_w && token.chars().count() > 1 {
                    let mut chunk = String::new();
                    let mut chunk_w = 0.0f32;
                    for ch in token.chars() {
                        let cw =
                            (char_advance(ch, &run.families, weight, run.italic, size, glyphs)
                                + ls)
                                .max(0.0);
                        if !chunk.is_empty() && chunk_w + cw > max_w {
                            append_segment(&mut cur_segs, run, size, ls, scale, &chunk, chunk_w);
                            cur_w += chunk_w;
                            cur_max_size = cur_max_size.max(size);
                            cur_max_ascent = cur_max_ascent.max(run_ascent);
                            push_line(
                                &mut cur_segs,
                                &mut cur_w,
                                &mut cur_max_size,
                                &mut cur_max_ascent,
                                &mut first_line,
                            );
                            chunk.clear();
                            chunk_w = 0.0;
                        }
                        chunk.push(ch);
                        chunk_w += cw;
                    }
                    if !chunk.is_empty() {
                        append_segment(&mut cur_segs, run, size, ls, scale, &chunk, chunk_w);
                        cur_w += chunk_w;
                        cur_max_size = cur_max_size.max(size);
                        cur_max_ascent = cur_max_ascent.max(run_ascent);
                    }
                } else {
                    if cur_w == 0.0 && token.trim().is_empty() {
                        continue;
                    }
                    if tok_w == 0.0 && !token.is_empty() {
                        tok_w = size * 0.3;
                    }
                    append_segment(&mut cur_segs, run, size, ls, scale, token, tok_w);
                    cur_w += tok_w;
                    cur_max_size = cur_max_size.max(size);
                    cur_max_ascent = cur_max_ascent.max(run_ascent);
                }
            }
        }
        if !cur_segs.is_empty() {
            push_line(
                &mut cur_segs,
                &mut cur_w,
                &mut cur_max_size,
                &mut cur_max_ascent,
                &mut first_line,
            );
        }
        if pi + 1 < paragraphs.len() {
            y += para.spc_aft * scale;
        }
    }

    LaidText {
        lines,
        total_height: y,
    }
}

/// 将同一样式的相邻 token 合并到行内片段中，减少 SVG `<text>` 节点数量。
fn append_segment(
    segs: &mut Vec<LaidSegment>,
    run: &StyledRun,
    size: f32,
    letter_spacing: f32,
    scale: f32,
    text: &str,
    width: f32,
) {
    let shift = run.baseline_shift * scale;
    if let Some(last) = segs.last_mut()
        && (last.size_pt - size).abs() < 0.01
        && (last.letter_spacing - letter_spacing).abs() < 0.01
        && last.bold == run.bold
        && last.italic == run.italic
        && last.underline == run.underline
        && last.strike == run.strike
        && last.color == run.color
        && (last.baseline_shift - shift).abs() < 0.01
        && last.families == run.families
    {
        last.text.push_str(text);
        last.width += width;
        return;
    }
    segs.push(LaidSegment {
        text: text.to_owned(),
        width,
        size_pt: size,
        letter_spacing,
        bold: run.bold,
        italic: run.italic,
        underline: run.underline,
        strike: run.strike,
        color: run.color,
        families: run.families.clone(),
        baseline_shift: shift,
    });
}

/// 把中英混排文字切分为可折行单元：英文按词+尾随空格切分，中日韩文字逐字切分（标点粘在前字）。
fn tokenize_for_wrap(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut iter = text.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        if is_cjk(ch) {
            let mut end = start + ch.len_utf8();
            while let Some(&(_, next)) = iter.peek() {
                if is_no_line_start(next) {
                    end += next.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            out.push(&text[start..end]);
        } else if ch.is_whitespace() {
            let mut end = start + ch.len_utf8();
            while let Some(&(_, next)) = iter.peek() {
                if next.is_whitespace() {
                    end += next.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            out.push(&text[start..end]);
        } else {
            let mut end = start + ch.len_utf8();
            while let Some(&(_, next)) = iter.peek() {
                if next.is_whitespace() || is_cjk(next) {
                    break;
                }
                end += next.len_utf8();
                iter.next();
                if matches!(next, '-' | '/' | '—') {
                    break;
                }
            }
            out.push(&text[start..end]);
        }
    }
    out
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F
    )
}

fn is_no_line_start(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '！'
            | '？'
            | '；'
            | '：'
            | '、'
            | '》'
            | '」'
            | '』'
            | '）'
            | '】'
            | ','
            | '.'
            | '!'
            | '?'
            | ';'
            | ':'
    )
}

fn char_advance(
    ch: char,
    families: &[String],
    weight: u16,
    italic: bool,
    size_pt: f32,
    glyphs: &dyn Glyphs,
) -> f32 {
    if let Some(g) = glyphs.glyph(families, weight, italic, ch) {
        return g.advance * size_pt;
    }
    if ch == ' ' {
        size_pt * 0.28
    } else if is_cjk(ch) {
        size_pt
    } else {
        size_pt * 0.55
    }
}

fn measure_text(
    text: &str,
    families: &[String],
    weight: u16,
    italic: bool,
    size_pt: f32,
    letter_spacing_pt: f32,
    glyphs: &dyn Glyphs,
) -> f32 {
    text.chars()
        .map(|c| {
            (char_advance(c, families, weight, italic, size_pt, glyphs) + letter_spacing_pt)
                .max(0.0)
        })
        .sum()
}

fn parse_spacing(node: Node<'_, '_>, base_size: f32) -> Option<f32> {
    if let Some(pts) = child(node, "spcPts")
        && let Some(val) = attr(pts, "val").and_then(|v| v.parse::<f32>().ok())
    {
        return Some((val / 100.0).max(0.0));
    }
    if let Some(pct) = child(node, "spcPct")
        && let Some(val) = attr(pct, "val").and_then(|v| v.parse::<f32>().ok())
    {
        return Some((val / 100_000.0 * base_size).max(0.0));
    }
    None
}
