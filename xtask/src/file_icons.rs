//! 系统文件关联文档图标的生成：输出 `crates/winc-app/assets/file-icons/*.svg`（大图与小图）
//! 并渲染打包为 `release/windows/icons/*.ico`。
//!
//! 视觉风格与 Winc 自身保持一致：克制、留白、精细线条与柔和纸面，配色直接沿用
//! `crates/winc-theme/src/kinds.rs` 的浅色主题色板。所有字母与符号均用纯矢量 `<path>` 绘制，
//! 不依赖系统字体，保证在各平台及 `winc-preview` 中的字形与对齐完全一致。

use std::fmt::Write as _;
use std::path::Path;

use crate::root;

/// Windows 文档 `.ico` 中包含的图像边长（像素），与安装包及 macOS 文档图标的 40px 分界一致。
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// 小图与大图的分界边长（像素）：不大于该尺寸时使用 `*-small.svg`。
const SMALL_LIMIT: u32 = 40;

/// 文档中央记号的种类。
#[derive(Clone, Copy)]
enum Emblem {
    /// 通用文档：纸面中央直接放置精致的 Winc 丝带标志。
    Plain,
    /// 语言缩写字母（由内置矢量字形拼接）。
    Letters(&'static str),
    /// 在 `44×28` 视口（中心 `(22, 14)`）内绘制的线条符号。
    Symbol(&'static str, f32),
}

/// 一种文件关联文档图标的定义。
struct Spec {
    /// 文件名主干（同时作为 SVG 与 ICO 的文件名）。
    name: &'static str,
    /// 主色（来自 `crates/winc-theme/src/kinds.rs` 浅色主题色板）。
    color: &'static str,
    /// 中央记号。
    emblem: Emblem,
}

/// 全部 29 种系统文档图标，与 `release/windows/installer.nsi` 及 `installer.wxs` 一一对应。
const SPECS: &[Spec] = &[
    Spec {
        name: "c",
        color: "#4A65A0",
        emblem: Emblem::Letters("C"),
    },
    Spec {
        name: "code",
        color: "#5F6570",
        emblem: Emblem::Symbol("M16.5 7l-7 7l7 7M27.5 7l7 7l-7 7", 2.9),
    },
    Spec {
        name: "config",
        color: "#B23A3A",
        emblem: Emblem::Symbol("M11 9.5h22M11 18.5h22M17 6.5v6M27 15.5v6", 2.8),
    },
    Spec {
        name: "cpp",
        color: "#3F5B99",
        emblem: Emblem::Letters("C++"),
    },
    Spec {
        name: "csharp",
        color: "#5A47B0",
        emblem: Emblem::Letters("C#"),
    },
    Spec {
        name: "file",
        color: "#3A66F5",
        emblem: Emblem::Plain,
    },
    Spec {
        name: "go",
        color: "#1C7F99",
        emblem: Emblem::Letters("GO"),
    },
    Spec {
        name: "java",
        color: "#B04F24",
        emblem: Emblem::Symbol(
            "M12 11.5h15.5v6a5.5 5.5 0 0 1-5.5 5.5h-4.5a5.5 5.5 0 0 1-5.5-5.5zM27.5 13h2.3a2.7 2.7 0 0 1 0 5.4h-2.3M10.5 25.5h18.5M17 8c0-1.4 1.2-2.2 1.2-3.5M22.5 8c0-1.4 1.2-2.2 1.2-3.5",
            2.4,
        ),
    },
    Spec {
        name: "javascript",
        color: "#9A7A0E",
        emblem: Emblem::Letters("JS"),
    },
    Spec {
        name: "json",
        color: "#93700F",
        emblem: Emblem::Symbol(
            "M17 6c-2.6 0-3 1.6-3 3.5v1.8c0 1.7-1 2.7-2.6 2.7c1.6 0 2.6 1 2.6 2.7v1.8c0 1.9.4 3.5 3 3.5M27 6c2.6 0 3 1.6 3 3.5v1.8c0 1.7 1 2.7 2.6 2.7c-1.6 0-2.6 1-2.6 2.7v1.8c0 1.9-.4 3.5-3 3.5",
            2.8,
        ),
    },
    Spec {
        name: "kotlin",
        color: "#7246B5",
        emblem: Emblem::Letters("KT"),
    },
    Spec {
        name: "lua",
        color: "#2D5EA8",
        emblem: Emblem::Letters("LUA"),
    },
    Spec {
        name: "markdown",
        color: "#44709E",
        emblem: Emblem::Symbol("M18 6l-2 16M28 6l-2 16M11.5 11h21M10.5 17h21", 2.8),
    },
    Spec {
        name: "markup",
        color: "#B04F24",
        emblem: Emblem::Symbol("M14.5 8l-6 6l6 6M29.5 8l6 6l-6 6M24.2 6l-4.4 16", 2.8),
    },
    Spec {
        name: "php",
        color: "#5D529E",
        emblem: Emblem::Letters("PHP"),
    },
    Spec {
        name: "project",
        color: "#1769FC",
        emblem: Emblem::Symbol(
            "M15.5 14h13a3 3 0 0 1 3 3v3a3 3 0 0 1-3 3h-13a3 3 0 0 1-3-3v-3a3 3 0 0 1 3-3zM15.2 9.8h13.6M18 5.8h8",
            2.6,
        ),
    },
    Spec {
        name: "python",
        color: "#2F6FB0",
        emblem: Emblem::Letters("PY"),
    },
    Spec {
        name: "ruby",
        color: "#B23A3A",
        emblem: Emblem::Letters("RB"),
    },
    Spec {
        name: "rust",
        color: "#B4551E",
        emblem: Emblem::Letters("RS"),
    },
    Spec {
        name: "script",
        color: "#3D7F35",
        emblem: Emblem::Symbol("M11.5 7.5l6.8 6.5l-6.8 6.5M22 20.5h10.5", 2.9),
    },
    Spec {
        name: "sql",
        color: "#16806F",
        emblem: Emblem::Letters("SQL"),
    },
    Spec {
        name: "style",
        color: "#2F68A8",
        emblem: Emblem::Letters("CSS"),
    },
    Spec {
        name: "swift",
        color: "#C4441E",
        emblem: Emblem::Letters("SW"),
    },
    Spec {
        name: "table",
        color: "#2E8540",
        emblem: Emblem::Symbol(
            "M10.5 6.5h23v15h-23zM10.5 11.5h23M10.5 16.5h23M18.2 6.5v15",
            2.2,
        ),
    },
    Spec {
        name: "text",
        color: "#5F6570",
        emblem: Emblem::Symbol("M11.5 8h21M11.5 14h21M11.5 20h13.5", 2.8),
    },
    Spec {
        name: "typescript",
        color: "#2D62B0",
        emblem: Emblem::Letters("TS"),
    },
    Spec {
        name: "vue",
        color: "#2E8540",
        emblem: Emblem::Letters("VUE"),
    },
    Spec {
        name: "yaml",
        color: "#A83E7F",
        emblem: Emblem::Letters("YML"),
    },
    Spec {
        name: "zig",
        color: "#B86B1A",
        emblem: Emblem::Letters("ZIG"),
    },
];

/// 返回字符 `ch` 在 `height = 16`（`y` 为 `6..=22`）字盒中的宽度与路径。
fn letter_glyph(ch: char) -> (f32, &'static str) {
    match ch {
        'A' => (10.8, "M.5 22L5.4 6L10.3 22M2.3 16.6H8.5"),
        'B' => (
            10.2,
            "M1 22V6H5.6C8.1 6 9.6 7.4 9.6 9.7C9.6 11.7 8.2 13 6.2 13.4C8.6 13.8 10 15.3 10 17.7C10 20.4 8.2 22 5.6 22H1ZM1 13.4H5.8",
        ),
        'C' => (
            10.5,
            "M10.2 9A5.4 5.2 0 0 0 5.5 6A5.2 5.4 0 0 0 .3 11.4V16.6A5.2 5.4 0 0 0 5.5 22A5.4 5.2 0 0 0 10.2 19",
        ),
        'E' => (9.4, "M8.8 6H1V22H8.8M1 13.8H7.4"),
        'G' => (
            11.0,
            "M10.6 9A5.4 5.2 0 0 0 5.6 6A5.2 5.4 0 0 0 .4 11.4V16.6A5.2 5.4 0 0 0 5.6 22A5.2 5.4 0 0 0 10.8 16.6V14.4H6.2",
        ),
        'H' => (10.4, "M1 6V22M9.4 6V22M1 13.8H9.4"),
        'I' => (5.2, "M.6 6H4.6M2.6 6V22M.6 22H4.6"),
        'J' => (9.5, "M8.2 6V16.8A4.2 5.2 0 0 1 4 22A4.2 4.6 0 0 1 .4 19.2"),
        'K' => (10.2, "M1 6V22M9.6 6L1.8 14.2M4.3 12L9.8 22"),
        'L' => (9.0, "M1 6V22H8.6"),
        'M' => (12.4, "M.8 22V6L6.2 15.5L11.6 6V22"),
        'O' => (
            11.0,
            "M5.5 6A5.2 5.4 0 0 0 .3 11.4V16.6A5.2 5.4 0 0 0 5.5 22A5.2 5.4 0 0 0 10.7 16.6V11.4A5.2 5.4 0 0 0 5.5 6Z",
        ),
        'P' => (
            10.0,
            "M1 22V6H5.8C8.4 6 10 7.6 10 10.2C10 12.8 8.4 14.4 5.8 14.4H1",
        ),
        'Q' => (
            11.0,
            "M5.5 6A5.2 5.4 0 0 0 .3 11.4V16.6A5.2 5.4 0 0 0 5.5 22A5.2 5.4 0 0 0 10.7 16.6V11.4A5.2 5.4 0 0 0 5.5 6ZM7.4 18.2L10.7 22.2",
        ),
        'R' => (
            10.2,
            "M1 22V6H5.7C8.2 6 9.8 7.5 9.8 10C9.8 12.5 8.2 14 5.7 14H1M6.1 14L10 22",
        ),
        'S' => (
            10.2,
            "M9.7 8.8C9.1 6.8 7.4 6 5.2 6C2.6 6 .8 7.4 .8 9.6C.8 11.8 2.4 12.8 5.2 13.6L6.3 14C8.7 14.7 10 15.8 10 18C10 20.4 8 22 5.1 22C2.6 22 1 20.9 .3 19.2",
        ),
        'T' => (10.6, "M.4 6H10.2M5.3 6V22"),
        'U' => (
            10.4,
            "M.8 6V16.6A4.4 5.4 0 0 0 5.2 22A4.4 5.4 0 0 0 9.6 16.6V6",
        ),
        'V' => (10.8, "M.6 6L5.4 22L10.2 6"),
        'W' => (13.6, "M.6 6L3.4 22L6.8 11.5L10.2 22L13 6"),
        'Y' => (10.6, "M.5 6L5.3 14L10.1 6M5.3 14V22"),
        'Z' => (9.8, "M.8 6H9.2L.8 22H9.2"),
        '+' => (7.4, "M3.7 9.8V18.2M.3 14H7.1"),
        '#' => (
            8.4,
            "M3.1 9.2L2.1 18.8M6.5 9.2L5.5 18.8M.5 12.3H7.9M.2 15.7H7.6",
        ),
        other => panic!("unsupported glyph letter: {other}"),
    }
}

/// 生成在 `44×28` 局部坐标系中水平居中（中心 `(22, 14)`）的字母 `<g>` 内容。
fn letters_svg(text: &str, color: &str, stroke_w: f32) -> String {
    let gap = if text.len() >= 3 { 2.5 } else { 3.5 };
    let glyphs: Vec<(f32, &str)> = text.chars().map(letter_glyph).collect();
    let total_w: f32 =
        glyphs.iter().map(|(w, _)| *w).sum::<f32>() + gap * glyphs.len().saturating_sub(1) as f32;
    let scale = if total_w > 33.0 {
        33.0 / total_w
    } else if text.len() == 1 {
        1.12
    } else {
        1.0
    };
    let mut x = -total_w / 2.0;
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<g transform="translate(22 14) scale({scale:.3}) translate(0 -14)" fill="none" stroke="{color}" stroke-width="{stroke_w:.2}" stroke-linecap="round" stroke-linejoin="round">"#,
    );
    for (w, path) in glyphs {
        let _ = write!(out, r#"<path transform="translate({x:.2} 0)" d="{path}"/>"#);
        x += w + gap;
    }
    out.push_str("</g>");
    out
}

/// Winc 丝带主轮廓与右侧蓝折面（原点对齐丝带几何中心 `(502.5, 563.5)`）。
const WINC_RIBBON_BODY: &str = "M 178 448 C 174 425, 193 405, 219 400 C 253 391, 288 402, 301 429 C 316 464, 339 533, 357 579 L 424 447 C 440 413, 468 398, 504 397 C 547 395, 579 412, 595 445 C 612 481, 636 541, 655 586 L 710 467 C 722 440, 739 430, 759 433 C 790 435, 817 450, 825 474 C 830 487, 823 503, 817 517 L 754 658 C 737 700, 706 729, 664 730 C 618 733, 584 711, 565 671 C 546 628, 529 567, 513 523 L 455 654 C 435 703, 405 729, 364 730 C 318 733, 286 714, 267 679 C 246 640, 209 536, 182 464 C 179 457, 178 452, 178 448 Z";
const WINC_RIBBON_FOLD: &str = "M 357 579 L 424 447 C 429 437, 435 430, 442 427 C 461 423, 479 442, 491 467 C 500 486, 507 506, 513 523 L 450 663 C 437 669, 422 667, 409 662 C 386 653, 371 618, 357 579 Z";
const WINC_RIBBON_ACCENT: &str = "M 655 586 L 710 467 C 722 440, 739 430, 759 433 C 790 435, 817 450, 825 474 C 830 487, 823 503, 817 517 L 754 658 C 751 664, 744 667, 736 668 C 714 672, 696 661, 682 645 C 671 632, 662 608, 655 586 Z";

/// 生成单个大图 SVG（`256×256`）：纯净对称纸张 + 克制矢量记号 + 底部精致石墨蓝 Winc 标志。
fn large_svg(spec: &Spec) -> String {
    let mut s = String::with_capacity(2800);
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">"#,
    );
    let _ = writeln!(s, "  <title>Winc {} document</title>", spec.name);
    s.push_str(
        r##"  <defs>
    <linearGradient id="paper" x1="128" y1="14" x2="128" y2="242" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#FFFFFF"/>
      <stop offset="0.72" stop-color="#F9FAFB"/>
      <stop offset="1" stop-color="#F1F3F6"/>
    </linearGradient>
    <linearGradient id="fold" x1="166" y1="58" x2="210" y2="14" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#DFE4EC"/>
      <stop offset="1" stop-color="#F2F4F8"/>
    </linearGradient>
    <linearGradient id="foldShadow" x1="188" y1="56" x2="188" y2="76" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#0F172A" stop-opacity="0.09"/>
      <stop offset="1" stop-color="#0F172A" stop-opacity="0"/>
    </linearGradient>
    <linearGradient id="border" x1="128" y1="14" x2="128" y2="242" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#D4DBE5"/>
      <stop offset="1" stop-color="#B8C1CE"/>
    </linearGradient>
    <linearGradient id="wincBody" x1="480" y1="397" x2="480" y2="731" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#353841"/>
      <stop offset="1" stop-color="#1A1C22"/>
    </linearGradient>
    <linearGradient id="wincMid" x1="382" y1="548" x2="491" y2="583" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#4A4E59"/>
      <stop offset="1" stop-color="#2B2E36"/>
    </linearGradient>
    <linearGradient id="wincAccent" x1="773" y1="437" x2="686" y2="668" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#7EA6FF"/>
      <stop offset="1" stop-color="#2F5CF0"/>
    </linearGradient>
    <clipPath id="page"><path d="M64 14h102l44 44v166a18 18 0 0 1-18 18H64a18 18 0 0 1-18-18V32a18 18 0 0 1 18-18z"/></clipPath>
  </defs>
  <path d="M64 19h102l44 44v166a18 18 0 0 1-18 18H64a18 18 0 0 1-18-18V37a18 18 0 0 1 18-18z" fill="#0F172A" opacity="0.05"/>
  <path d="M64 16h102l44 44v166a18 18 0 0 1-18 18H64a18 18 0 0 1-18-18V34a18 18 0 0 1 18-18z" fill="#0F172A" opacity="0.04"/>
  <path d="M64 14h102l44 44v166a18 18 0 0 1-18 18H64a18 18 0 0 1-18-18V32a18 18 0 0 1 18-18z" fill="url(#paper)"/>
  <g clip-path="url(#page)">
    <path d="M164 56h48v20h-34a14 14 0 0 1-14-14z" fill="url(#foldShadow)"/>
  </g>
  <path d="M166 14v30a14 14 0 0 0 14 14h30z" fill="url(#fold)"/>
  <path d="M64 15.25h101.5L208.75 58.5V224A16.75 16.75 0 0 1 192 240.75H64A16.75 16.75 0 0 1 47.25 224V32A16.75 16.75 0 0 1 64 15.25zM166 15.25V44a14 14 0 0 0 14 14h28.75" fill="none" stroke="url(#border)" stroke-width="2.5" stroke-linejoin="round"/>
"##,
    );

    match spec.emblem {
        Emblem::Plain => {
            // 通用文档：中央直接放一枚精致克制的石墨蓝 Winc 丝带。
            let _ = writeln!(
                s,
                r#"  <g transform="translate(128 134) scale(0.132) translate(-502.5 -563.5)">
    <path d="{WINC_RIBBON_BODY}" fill="url(#wincBody)"/>
    <path d="{WINC_RIBBON_FOLD}" fill="url(#wincMid)"/>
    <path d="{WINC_RIBBON_ACCENT}" fill="url(#wincAccent)"/>
  </g>"#,
            );
        }
        Emblem::Letters(text) => {
            let inner = letters_svg(text, spec.color, 3.0);
            let _ = writeln!(
                s,
                r#"  <g transform="translate(128 118) scale(2.85) translate(-22 -14)">{inner}</g>"#,
            );
            s.push_str(r##"  <line x1="78" y1="184" x2="178" y2="184" stroke="#E5E9F0" stroke-width="1.5" stroke-linecap="round"/>"##);
            s.push('\n');
            let _ = writeln!(
                s,
                r#"  <g transform="translate(128 212) scale(0.068) translate(-502.5 -563.5)">
    <path d="{WINC_RIBBON_BODY}" fill="url(#wincBody)"/>
    <path d="{WINC_RIBBON_FOLD}" fill="url(#wincMid)"/>
    <path d="{WINC_RIBBON_ACCENT}" fill="url(#wincAccent)"/>
  </g>"#,
            );
        }
        Emblem::Symbol(path, width) => {
            let _ = writeln!(
                s,
                r#"  <g transform="translate(128 118) scale(3.15) translate(-22 -14)" fill="none" stroke="{}" stroke-width="{width:.2}" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></g>"#,
                spec.color,
            );
            s.push_str(r##"  <line x1="78" y1="184" x2="178" y2="184" stroke="#E5E9F0" stroke-width="1.5" stroke-linecap="round"/>"##);
            s.push('\n');
            let _ = writeln!(
                s,
                r#"  <g transform="translate(128 212) scale(0.068) translate(-502.5 -563.5)">
    <path d="{WINC_RIBBON_BODY}" fill="url(#wincBody)"/>
    <path d="{WINC_RIBBON_FOLD}" fill="url(#wincMid)"/>
    <path d="{WINC_RIBBON_ACCENT}" fill="url(#wincAccent)"/>
  </g>"#,
            );
        }
    }

    s.push_str("</svg>\n");
    s
}

/// 生成单个小图 SVG（`32×32`）：纯净白纸 + 居中清晰彩色记号 + 底部极细色线（无黑底条）。
fn small_svg(spec: &Spec) -> String {
    let mut s = String::with_capacity(950);
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32">"#,
    );
    let _ = writeln!(s, "  <title>Winc {} document, small</title>", spec.name);
    s.push_str(
        r##"  <defs>
    <clipPath id="p"><path d="M7.5 1.5h12.5l6.5 6.5v20a2.5 2.5 0 0 1-2.5 2.5h-16.5a2.5 2.5 0 0 1-2.5-2.5v-24a2.5 2.5 0 0 1 2.5-2.5z"/></clipPath>
  </defs>
  <path d="M7.5 1.5h12.5l6.5 6.5v20a2.5 2.5 0 0 1-2.5 2.5h-16.5a2.5 2.5 0 0 1-2.5-2.5v-24a2.5 2.5 0 0 1 2.5-2.5z" fill="#FFFFFF"/>
"##,
    );
    let _ = writeln!(
        s,
        r#"  <g clip-path="url(#p)"><rect x="5" y="27.5" width="22" height="3.5" fill="{}" opacity="0.88"/></g>"#,
        spec.color,
    );
    s.push_str(
        r##"  <path d="M20 1.5v4.5a2 2 0 0 0 2 2h4.5" fill="#E6EAF0"/>
  <path d="M7.5 1.5h12.5l6.5 6.5v20a2.5 2.5 0 0 1-2.5 2.5h-16.5a2.5 2.5 0 0 1-2.5-2.5v-24a2.5 2.5 0 0 1 2.5-2.5zM20 1.5v4.5a2 2 0 0 0 2 2h4.5" fill="none" stroke="#B0B8C5" stroke-linejoin="round"/>
"##,
    );
    match spec.emblem {
        Emblem::Plain => {
            s.push_str(
                r##"  <path d="M10.2 14l2.2 6.2l3.1-5.2l3.1 5.2" fill="none" stroke="#242730" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M18.6 20.2L21.2 14" fill="none" stroke="#3A66F5" stroke-width="2" stroke-linecap="round"/>
"##,
            );
        }
        Emblem::Letters(text) => {
            let inner = letters_svg(text, spec.color, 3.6);
            let _ = writeln!(
                s,
                r#"  <g transform="translate(15.8 17.2) scale(0.49) translate(-22 -14)">{inner}</g>"#,
            );
        }
        Emblem::Symbol(path, width) => {
            let _ = writeln!(
                s,
                r#"  <g transform="translate(15.8 17.2) scale(0.54) translate(-22 -14)" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></g>"#,
                spec.color,
                width + 0.4,
            );
        }
    }
    s.push_str("</svg>\n");
    s
}

/// 生成全部文件关联 SVG 并渲染为 Windows `.ico`。
///
/// 若 `preview` 为 `Some(path)`，同时输出一张包含浅色/深色背景对比的预览图到该路径。
///
/// # Errors
///
/// 写入 SVG、解析渲染或写入 `.ico`/预览图失败时返回原因。
pub fn write(preview: Option<&Path>) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let svg_dir = root().join("crates/winc-app/assets/file-icons");
    let ico_dir = root().join("release/windows/icons");
    std::fs::create_dir_all(&svg_dir).map_err(io)?;
    std::fs::create_dir_all(&ico_dir).map_err(io)?;

    let mut rendered_preview = Vec::new();

    for spec in SPECS {
        let large_text = large_svg(spec);
        let small_text = small_svg(spec);
        std::fs::write(svg_dir.join(format!("{}.svg", spec.name)), &large_text).map_err(io)?;
        std::fs::write(
            svg_dir.join(format!("{}-small.svg", spec.name)),
            &small_text,
        )
        .map_err(io)?;

        let large_pic = winc_preview::svg::load(&large_text, None, None)?;
        let small_pic = winc_preview::svg::load(&small_text, None, None)?;

        let mut images = Vec::with_capacity(ICO_SIZES.len());
        for size in ICO_SIZES {
            let pic = if size <= SMALL_LIMIT {
                &small_pic
            } else {
                &large_pic
            };
            let pixels = pic.render(size, size);
            let png_bytes = encode_png(size, size, &pixels.rgba)?;
            images.push((size, png_bytes));
        }

        let ico = encode_ico(&images);
        std::fs::write(ico_dir.join(format!("{}.ico", spec.name)), ico).map_err(io)?;

        if preview.is_some() {
            rendered_preview.push((
                large_pic.render(96, 96).rgba,
                small_pic.render(32, 32).rgba,
                small_pic.render(16, 16).rgba,
            ));
        }
    }

    if let Some(path) = preview {
        write_preview(path, &rendered_preview)?;
    }

    println!(
        "已生成 {} 套文档图标（{} 个 SVG + {} 个 Windows .ico）",
        SPECS.len(),
        SPECS.len() * 2,
        SPECS.len(),
    );
    Ok(())
}

/// 将 RGBA 像素编码为 PNG 字节。
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// 将若干 PNG 帧打包成 `.ico` 文件字节。
fn encode_ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = images.len() as u16;
    let mut ico = Vec::new();
    ico.extend([0, 0, 1, 0]);
    ico.extend(count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (size, bytes) in images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        ico.extend([dim, dim, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((bytes.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        offset += bytes.len();
    }
    for (_, bytes) in images {
        ico.extend(bytes);
    }
    ico
}

/// 输出一张预览联系表（上半浅灰白底，下半深灰底），展示每套图标的 96px、32px 和 16px 效果。
fn write_preview(path: &Path, items: &[(Vec<u8>, Vec<u8>, Vec<u8>)]) -> Result<(), String> {
    let cols = 6u32;
    let rows = (items.len() as u32).div_ceil(cols);
    let cell_w = 160u32;
    let cell_h = 116u32;
    let pad = 20u32;
    let half_h = pad * 2 + rows * cell_h;
    let width = pad * 2 + cols * cell_w;
    let height = half_h * 2;
    let mut canvas = vec![0u8; (width * height * 4) as usize];

    let fill_bg = |canvas: &mut [u8], y0: u32, y1: u32, bg: [u8; 4]| {
        for y in y0..y1 {
            for x in 0..width {
                let idx = ((y * width + x) * 4) as usize;
                canvas[idx..idx + 4].copy_from_slice(&bg);
            }
        }
    };
    fill_bg(&mut canvas, 0, half_h, [245, 247, 250, 255]);
    fill_bg(&mut canvas, half_h, height, [26, 28, 34, 255]);

    for y_off in [0u32, half_h] {
        for (i, (large, mid, tiny)) in items.iter().enumerate() {
            let col = i as u32 % cols;
            let row = i as u32 / cols;
            let cx = pad + col * cell_w;
            let cy = y_off + pad + row * cell_h;
            blit(&mut canvas, width, cx + 8, cy + 10, 96, large);
            blit(&mut canvas, width, cx + 112, cy + 20, 32, mid);
            blit(&mut canvas, width, cx + 120, cy + 68, 16, tiny);
        }
    }

    let png = encode_png(width, height, &canvas)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, png).map_err(|e| e.to_string())
}

/// 将 `size×size` 的 RGBA 图像以标准 alpha 混合叠画到 `canvas` 上。
fn blit(canvas: &mut [u8], cw: u32, dx: u32, dy: u32, size: u32, src: &[u8]) {
    for y in 0..size {
        for x in 0..size {
            let si = ((y * size + x) * 4) as usize;
            let sa = src[si + 3] as u32;
            if sa == 0 {
                continue;
            }
            let di = (((dy + y) * cw + (dx + x)) * 4) as usize;
            let inv = 255 - sa;
            for c in 0..3 {
                canvas[di + c] =
                    ((src[si + c] as u32 * sa + canvas[di + c] as u32 * inv) / 255) as u8;
            }
            canvas[di + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_icon_svg_renders_cleanly() {
        for spec in SPECS {
            let large = winc_preview::svg::load(&large_svg(spec), None, None).unwrap();
            let small = winc_preview::svg::load(&small_svg(spec), None, None).unwrap();
            assert_eq!(
                large.render(64, 64).rgba.len(),
                64 * 64 * 4,
                "{}",
                spec.name
            );
            assert_eq!(
                small.render(16, 16).rgba.len(),
                16 * 16 * 4,
                "{}",
                spec.name
            );
        }
    }
}
