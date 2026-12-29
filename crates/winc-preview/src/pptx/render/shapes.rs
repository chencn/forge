//! PPTX 预设几何与自定义路径（`<a:prstGeom>` / `<a:custGeom>`）、箭头与变换。

use std::fmt::Write as _;

use roxmltree::Node;

use crate::ooxml::{attr, child};

use super::super::theme::{BoxTransform, EMU_PER_PT, StrokePaint, svg_rgba};

/// 生成围绕盒子中心旋转与镜像的 SVG `transform` 字符串。
pub(super) fn append_box_transform(out: &mut String, xfrm: BoxTransform) {
    let cx = xfrm.x + xfrm.w * 0.5;
    let cy = xfrm.y + xfrm.h * 0.5;
    if xfrm.rot_deg.abs() > 0.01 {
        let _ = write!(out, " rotate({:.3} {cx:.3} {cy:.3})", xfrm.rot_deg);
    }
    if xfrm.flip_h || xfrm.flip_v {
        let sx = if xfrm.flip_h { -1.0 } else { 1.0 };
        let sy = if xfrm.flip_v { -1.0 } else { 1.0 };
        let _ = write!(
            out,
            " translate({cx:.3} {cy:.3}) scale({sx} {sy}) translate({:.3} {:.3})",
            -cx, -cy
        );
    }
}

pub(super) fn stroke_svg_attr(st: &StrokePaint) -> String {
    let (hex, alpha) = svg_rgba(st.color);
    let mut s = format!("stroke=\"{hex}\" stroke-width=\"{:.2}\"", st.width_pt);
    if let Some(a) = alpha {
        let _ = write!(s, " stroke-opacity=\"{a:.3}\"");
    }
    if let Some(dash) = st.dash {
        let _ = write!(s, " stroke-dasharray=\"{dash}\"");
    }
    s
}

/// 在 `(x2, y2)` 处沿 `(x1, y1) -> (x2, y2)` 方向绘制实心三角形箭头。
pub(super) fn emit_arrowhead(
    out: &mut String,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    st: &StrokePaint,
) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let size = (st.width_pt * 4.5).clamp(5.0, 14.0);
    let half = size * 0.48;
    let bx = x2 - ux * size;
    let by = y2 - uy * size;
    let p1x = bx - uy * half;
    let p1y = by + ux * half;
    let p2x = bx + uy * half;
    let p2y = by - ux * half;
    let (hex, _) = svg_rgba(st.color);
    let _ = write!(
        out,
        "<polygon points=\"{x2:.2},{y2:.2} {p1x:.2},{p1y:.2} {p2x:.2},{p2y:.2}\" fill=\"{hex}\"/>"
    );
}

/// 为预设形状（`<a:prstGeom>`）或自定义路径（`<a:custGeom>`）生成相对 `(0, 0, w, h)` 的 SVG `d` 路径。
pub(super) fn shape_geometry_path(
    prst: Option<&str>,
    sp_pr: Option<Node<'_, '_>>,
    cust_geom: Option<Node<'_, '_>>,
    w: f32,
    h: f32,
) -> Option<String> {
    if let Some(cg) = cust_geom
        && let Some(d) = custom_geometry_path(cg, w, h)
    {
        return Some(d);
    }
    let prst = prst?;
    let av_val = |name: &str| -> Option<f32> {
        sp_pr
            .and_then(|pr| child(pr, "prstGeom"))
            .and_then(|g| child(g, "avLst"))
            .into_iter()
            .flat_map(|lst| lst.children())
            .find(|gd| gd.tag_name().name() == "gd" && attr(*gd, "name") == Some(name))
            .and_then(|gd| attr(gd, "fmla")?.strip_prefix("val ")?.parse::<f32>().ok())
    };

    let d = match prst {
        "rect" => format!("M 0 0 H {w:.2} V {h:.2} H 0 Z"),
        "roundRect" | "snip1Rect" | "wedgeRoundRectCallout" => {
            let adj = av_val("adj").map(|v| v / 100_000.0).unwrap_or(0.16667);
            let r = (w.min(h) * adj).clamp(0.0, w.min(h) * 0.5);
            format!(
                "M {r:.2} 0 H {:.2} A {r:.2} {r:.2} 0 0 1 {w:.2} {r:.2} V {:.2} A {r:.2} {r:.2} 0 0 1 {:.2} {h:.2} H {r:.2} A {r:.2} {r:.2} 0 0 1 0 {:.2} V {r:.2} A {r:.2} {r:.2} 0 0 1 {r:.2} 0 Z",
                w - r,
                h - r,
                w - r,
                h - r
            )
        }
        "ellipse" | "oval" => {
            let rx = w * 0.5;
            let ry = h * 0.5;
            format!(
                "M {rx:.2} 0 A {rx:.2} {ry:.2} 0 1 1 {rx:.2} {h:.2} A {rx:.2} {ry:.2} 0 1 1 {rx:.2} 0 Z"
            )
        }
        "triangle" => format!("M {:.2} 0 L {w:.2} {h:.2} L 0 {h:.2} Z", w * 0.5),
        "rtTriangle" => format!("M 0 0 L {w:.2} {h:.2} L 0 {h:.2} Z"),
        "diamond" => format!(
            "M {:.2} 0 L {w:.2} {:.2} L {:.2} {h:.2} L 0 {:.2} Z",
            w * 0.5,
            h * 0.5,
            w * 0.5,
            h * 0.5
        ),
        "parallelogram" => {
            let dx = w * 0.2;
            format!("M {dx:.2} 0 L {w:.2} 0 L {:.2} {h:.2} L 0 {h:.2} Z", w - dx)
        }
        "trapezoid" => {
            let dx = w * 0.2;
            format!("M {dx:.2} 0 L {:.2} 0 L {w:.2} {h:.2} L 0 {h:.2} Z", w - dx)
        }
        "pentagon" => format!(
            "M {:.2} 0 L {w:.2} {:.2} L {:.2} {h:.2} L {:.2} {h:.2} L 0 {:.2} Z",
            w * 0.5,
            h * 0.38,
            w * 0.81,
            w * 0.19,
            h * 0.38
        ),
        "hexagon" => format!(
            "M {:.2} 0 L {:.2} 0 L {w:.2} {:.2} L {:.2} {h:.2} L {:.2} {h:.2} L 0 {:.2} Z",
            w * 0.25,
            w * 0.75,
            h * 0.5,
            w * 0.75,
            w * 0.25,
            h * 0.5
        ),
        "octagon" => {
            let c = w.min(h) * 0.29;
            format!(
                "M {c:.2} 0 H {:.2} L {w:.2} {c:.2} V {:.2} L {:.2} {h:.2} H {c:.2} L 0 {:.2} V {c:.2} Z",
                w - c,
                h - c,
                w - c,
                h - c
            )
        }
        "rightArrow" => {
            let head = (w * 0.35).min(h * 0.65);
            let y1 = h * 0.25;
            let y2 = h * 0.75;
            format!(
                "M 0 {y1:.2} H {:.2} V 0 L {w:.2} {:.2} L {:.2} {h:.2} V {y2:.2} H 0 Z",
                w - head,
                h * 0.5,
                w - head
            )
        }
        "leftArrow" => {
            let head = (w * 0.35).min(h * 0.65);
            let y1 = h * 0.25;
            let y2 = h * 0.75;
            format!(
                "M {w:.2} {y1:.2} H {head:.2} V 0 L 0 {:.2} L {head:.2} {h:.2} V {y2:.2} H {w:.2} Z",
                h * 0.5
            )
        }
        "downArrow" => {
            let head = (h * 0.35).min(w * 0.65);
            let x1 = w * 0.25;
            let x2 = w * 0.75;
            format!(
                "M {x1:.2} 0 H {x2:.2} V {:.2} H {w:.2} L {:.2} {h:.2} L 0 {:.2} H {x1:.2} Z",
                h - head,
                w * 0.5,
                h - head
            )
        }
        "upArrow" => {
            let head = (h * 0.35).min(w * 0.65);
            let x1 = w * 0.25;
            let x2 = w * 0.75;
            format!(
                "M {x1:.2} {h:.2} H {x2:.2} V {head:.2} H {w:.2} L {:.2} 0 L 0 {head:.2} H {x1:.2} Z",
                w * 0.5
            )
        }
        "chevron" => {
            let tip = (w * 0.25).min(h * 0.5);
            format!(
                "M 0 0 H {:.2} L {w:.2} {:.2} L {:.2} {h:.2} H 0 L {tip:.2} {:.2} Z",
                w - tip,
                h * 0.5,
                w - tip,
                h * 0.5
            )
        }
        "homePlate" => {
            let tip = (w * 0.25).min(h * 0.5);
            format!(
                "M 0 0 H {:.2} L {w:.2} {:.2} L {:.2} {h:.2} H 0 Z",
                w - tip,
                h * 0.5,
                w - tip
            )
        }
        "plus" => {
            let t = w.min(h) * 0.33;
            let x1 = (w - t) * 0.5;
            let x2 = x1 + t;
            let y1 = (h - t) * 0.5;
            let y2 = y1 + t;
            format!(
                "M {x1:.2} 0 H {x2:.2} V {y1:.2} H {w:.2} V {y2:.2} H {x2:.2} V {h:.2} H {x1:.2} V {y2:.2} H 0 V {y1:.2} H {x1:.2} Z"
            )
        }
        "star5" => {
            let mut s = String::new();
            let (cx, cy) = (w * 0.5, h * 0.5);
            let (rx, ry) = (w * 0.5, h * 0.5);
            for i in 0..10 {
                let r_scale = if i % 2 == 0 { 1.0 } else { 0.382 };
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let px = cx + rx * r_scale * a.cos();
                let py = cy + ry * r_scale * a.sin();
                let cmd = if i == 0 { "M" } else { "L" };
                let _ = write!(s, "{cmd} {px:.2} {py:.2} ");
            }
            s.push('Z');
            s
        }
        "bentConnector2" | "bentConnector3" => {
            format!("M 0 0 H {:.2} V {h:.2} H {w:.2}", w * 0.5)
        }
        _ => return None,
    };
    Some(d)
}

/// 将 `<a:custGeom>/<a:pathLst>` 自定义几何路径缩放为相对 `(0, 0, w, h)` 的 SVG `d` 串。
fn custom_geometry_path(cust_geom: Node<'_, '_>, w: f32, h: f32) -> Option<String> {
    let path_lst = child(cust_geom, "pathLst")?;
    let mut out = String::new();
    for path in path_lst
        .children()
        .filter(|n| n.tag_name().name() == "path")
    {
        let pw = attr(path, "w")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(w * EMU_PER_PT);
        let ph = attr(path, "h")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(h * EMU_PER_PT);
        let sx = w / pw;
        let sy = h / ph;
        let pt = |n: Node<'_, '_>| -> Option<(f32, f32)> {
            let x = attr(n, "x")?.parse::<f32>().ok()? * sx;
            let y = attr(n, "y")?.parse::<f32>().ok()? * sy;
            Some((x, y))
        };
        let mut cur = (0.0f32, 0.0f32);
        for cmd in path.children().filter(Node::is_element) {
            match cmd.tag_name().name() {
                "moveTo" => {
                    if let Some((x, y)) = child(cmd, "pt").and_then(pt) {
                        cur = (x, y);
                        let _ = write!(out, "M {x:.2} {y:.2} ");
                    }
                }
                "lnTo" => {
                    if let Some((x, y)) = child(cmd, "pt").and_then(pt) {
                        cur = (x, y);
                        let _ = write!(out, "L {x:.2} {y:.2} ");
                    }
                }
                "cubicBezTo" => {
                    let pts: Vec<(f32, f32)> = cmd
                        .children()
                        .filter(|n| n.tag_name().name() == "pt")
                        .filter_map(pt)
                        .collect();
                    if pts.len() == 3 {
                        cur = pts[2];
                        let _ = write!(
                            out,
                            "C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} ",
                            pts[0].0, pts[0].1, pts[1].0, pts[1].1, pts[2].0, pts[2].1
                        );
                    }
                }
                "quadBezTo" => {
                    let pts: Vec<(f32, f32)> = cmd
                        .children()
                        .filter(|n| n.tag_name().name() == "pt")
                        .filter_map(pt)
                        .collect();
                    if pts.len() == 2 {
                        cur = pts[1];
                        let _ = write!(
                            out,
                            "Q {:.2} {:.2} {:.2} {:.2} ",
                            pts[0].0, pts[0].1, pts[1].0, pts[1].1
                        );
                    }
                }
                "arcTo" => {
                    if let (Some(wr), Some(hr), Some(st), Some(sw)) = (
                        attr(cmd, "wR").and_then(|v| v.parse::<f32>().ok()),
                        attr(cmd, "hR").and_then(|v| v.parse::<f32>().ok()),
                        attr(cmd, "stAng").and_then(|v| v.parse::<f32>().ok()),
                        attr(cmd, "swAng").and_then(|v| v.parse::<f32>().ok()),
                    ) {
                        let rx = (wr * sx).abs();
                        let ry = (hr * sy).abs();
                        if rx > 0.01 && ry > 0.01 {
                            let st_rad = (st / 60_000.0).to_radians();
                            let sw_deg = sw / 60_000.0;
                            let end_rad = (st / 60_000.0 + sw_deg).to_radians();
                            let cx = cur.0 - rx * st_rad.cos();
                            let cy = cur.1 - ry * st_rad.sin();
                            let ex = cx + rx * end_rad.cos();
                            let ey = cy + ry * end_rad.sin();
                            let large = if sw_deg.abs() > 180.0 { 1 } else { 0 };
                            let sweep = if sw_deg >= 0.0 { 1 } else { 0 };
                            cur = (ex, ey);
                            let _ =
                                write!(out, "A {rx:.2} {ry:.2} 0 {large} {sweep} {ex:.2} {ey:.2} ");
                        }
                    }
                }
                "close" => out.push_str("Z "),
                _ => {}
            }
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
